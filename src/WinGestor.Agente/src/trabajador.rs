//! Procesos de WinGestor.Motor.exe que lanza el agente y su canal con ellos.
//!
//! El agente lanza `WinGestor.Motor.exe --comprobar` (y `--instalar-servicio` desde el menú) como un programa normal,
//! sin redirigir su entrada ni su salida. Hablan por una **tubería con nombre** que crea el agente:
//! `\\.\pipe\WinGestor.Agente.<sesión>` (canal.rs del motor es el otro extremo; han de cambiar a la vez):
//!
//! - Solo el usuario que ejecuta el agente puede abrirla; nunca desde otro equipo (PIPE_REJECT_REMOTE_CLIENTS y
//!   la red denegada en sus permisos).
//! - Se crea con FILE_FLAG_FIRST_PIPE_INSTANCE: si otro programa la ha creado antes, el agente no se une a ella.
//! - Solo se aceptan conexiones de procesos que este agente acaba de lanzar (por su identificador de proceso).
//!   WinGestor.Motor.exe, por su parte, comprueba que quien atiende la tubería es WinGestor.Agente.exe de su carpeta.
//!
//! Protocolo: una línea JSON por mensaje, como el del servicio. Lo primero que manda WinGestor.Motor.exe es su saludo con
//! la versión del protocolo ([`PROTOCOLO`]); si no coincide (p. ej. un WinGestor.Motor.exe viejo que sigue en marcha tras
//! una actualización), el agente lo anota y cierra la conexión en vez de malinterpretar sus mensajes.
//!
//! ```text
//! motor → agente  {"Tipo":"hola","Version":1,"App":"1.16.0"}
//!                         {"Tipo":"estado","Texto":"Buscando actualizaciones…"}
//!                         {"Tipo":"aviso","Titulo":"Actualizados 2 elementos","Texto":"Ollama, Git","Error":false}
//! agente → motor  {"Orden":"buscar"}   (también "salir", "intervalo", "buscar-version", "instalar-version")
//! ```

use std::collections::{HashMap, VecDeque};
use std::io;
use std::process::{Child, Command, Stdio};
use std::ptr::null_mut;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError, HANDLE, HWND, INVALID_HANDLE_VALUE,
    LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
};
use windows_sys::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{CreateEventW, GetCurrentProcess, GetCurrentProcessId, OpenProcessToken};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::registro;
use crate::util::{self, ancho};

/// Mensaje a la ventana: hay eventos nuevos en la cola.
pub const MENSAJE_EVENTO: u32 = WM_APP + 2;

/// Versión del protocolo de la tubería: súbela (aquí y en canal.rs del motor) si cambia el formato de los mensajes.
pub const PROTOCOLO: u64 = 1;

/// Conexiones a la vez (la comprobación y alguna tarea del menú).
const MAX_CONEXIONES: u32 = 4;
/// Una línea más larga se considera un error del otro lado y se cierra la conexión.
const MAX_LINEA: usize = 64 * 1024;

pub enum Evento {
    Estado(String),
    Aviso { titulo: String, texto: String, error: bool },
    /// El proceso ha cerrado su conexión (ha terminado).
    Terminado,
}

/// Una conexión abierta con un proceso (se cierra al soltar la última referencia).
struct Tuberia(HANDLE);

// SAFETY: un HANDLE de tubería abierto en modo superpuesto se puede usar desde varios hilos a la vez.
unsafe impl Send for Tuberia {}
unsafe impl Sync for Tuberia {}

impl Drop for Tuberia {
    fn drop(&mut self) {
        // SAFETY: el handle es de esta conexión y nadie más lo cierra.
        unsafe {
            DisconnectNamedPipe(self.0);
            CloseHandle(self.0);
        }
    }
}

impl Tuberia {
    /// Una operación de E/S superpuesta, esperando a que termine. Devuelve los bytes transferidos.
    fn operar(&self, operacion: impl FnOnce(HANDLE, *mut OVERLAPPED) -> i32) -> io::Result<u32> {
        // SAFETY: el evento y la estructura OVERLAPPED viven hasta que la operación termina (se espera aquí).
        unsafe {
            let evento = CreateEventW(null_mut(), 1, 0, null_mut());
            if evento.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mut superpuesta: OVERLAPPED = std::mem::zeroed();
            superpuesta.hEvent = evento;
            let mut bytes = 0;
            let resultado = if operacion(self.0, &mut superpuesta) != 0 || GetLastError() == ERROR_IO_PENDING {
                if GetOverlappedResult(self.0, &superpuesta, &mut bytes, 1) != 0 {
                    Ok(bytes)
                } else {
                    Err(io::Error::last_os_error())
                }
            } else {
                Err(io::Error::last_os_error())
            };
            CloseHandle(evento);
            resultado
        }
    }

    fn leer(&self, buffer: &mut [u8]) -> io::Result<u32> {
        // SAFETY: el buffer vive hasta que la operación termina.
        self.operar(|h, o| unsafe { ReadFile(h, buffer.as_mut_ptr(), buffer.len() as u32, null_mut(), o) })
    }

    fn escribir(&self, datos: &[u8]) -> io::Result<()> {
        // SAFETY: los datos viven hasta que la operación termina.
        self.operar(|h, o| unsafe { WriteFile(h, datos.as_ptr(), datos.len() as u32, null_mut(), o) })?;
        Ok(())
    }
}

#[derive(Default)]
struct Compartido {
    /// Procesos lanzados por el agente que aún no se han conectado: identificador de proceso → número propio.
    esperados: HashMap<u32, u32>,
    /// Conexiones abiertas, por número propio.
    conexiones: HashMap<u32, Arc<Tuberia>>,
    /// Órdenes enviadas antes de que el proceso se conectara.
    pendientes: HashMap<u32, Vec<String>>,
    /// Eventos para la ventana.
    eventos: VecDeque<(u32, Evento)>,
}

/// La tubería del agente y lo que llega por ella. La ventana recoge los eventos al recibir MENSAJE_EVENTO.
#[derive(Clone)]
pub struct Canal {
    compartido: Arc<Mutex<Compartido>>,
    ventana: usize,
    nombre: Arc<str>,
}

impl Canal {
    /// Crea la tubería y empieza a atender conexiones en un hilo aparte.
    pub fn abrir(ventana: HWND) -> Self {
        Self::abrir_en(ventana, &nombre_tuberia())
    }

    /// Como [`Canal::abrir`], con otro nombre de tubería (las pruebas usan uno propio).
    fn abrir_en(ventana: HWND, nombre: &str) -> Self {
        let canal = Self { compartido: Arc::default(), ventana: ventana as usize, nombre: nombre.into() };
        let copia = canal.clone();
        std::thread::spawn(move || {
            if let Err(e) = copia.atender() {
                registro::escribir(&tf!(
                    "No se pudo crear la tubería del agente: {e}",
                    "Could not create the agent's pipe: {e}"
                ));
            }
        });
        canal
    }

    pub fn sacar(&self) -> Vec<(u32, Evento)> {
        self.compartido.lock().map(|mut c| c.eventos.drain(..).collect()).unwrap_or_default()
    }

    fn meter(&self, id: u32, evento: Evento) {
        if let Ok(mut c) = self.compartido.lock() {
            c.eventos.push_back((id, evento));
        }
        // SAFETY: la ventana vive mientras viva el agente; si ya no existe, PostMessageW solo falla.
        unsafe { PostMessageW(self.ventana as HWND, MENSAJE_EVENTO, 0, 0) };
    }

    fn esperar(&self, pid: u32, id: u32) {
        if let Ok(mut c) = self.compartido.lock() {
            c.esperados.insert(pid, id);
        }
    }

    fn olvidar(&self, id: u32) {
        if let Ok(mut c) = self.compartido.lock() {
            c.esperados.retain(|_, v| *v != id);
            c.conexiones.remove(&id);
            c.pendientes.remove(&id);
        }
    }

    /// Envía una orden al proceso; si aún no se ha conectado, se le envía al conectarse.
    fn enviar(&self, id: u32, orden: &str) {
        let linea = format!("{}\n", json!({ "Orden": orden }));
        let tuberia = {
            let Ok(mut c) = self.compartido.lock() else { return };
            match c.conexiones.get(&id) {
                Some(t) => t.clone(),
                None => {
                    c.pendientes.entry(id).or_default().push(linea);
                    return;
                }
            }
        };
        let _ = tuberia.escribir(linea.as_bytes());
    }

    fn atender(&self) -> io::Result<()> {
        let nombre = ancho(&*self.nombre);
        // Solo el usuario del agente; la red, denegada. El propietario es el propio usuario.
        let sddl = ancho(format!("D:P(D;;GA;;;NU)(A;;GA;;;{})", sid_actual()?));
        let mut descriptor = null_mut();
        // SAFETY: cadena terminada en cero; el descriptor dura lo que el proceso (no se libera).
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut descriptor, null_mut())
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let atributos = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };

        let mut primera = true;
        loop {
            let flags = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | if primera { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
            // SAFETY: nombre y atributos válidos mientras dura la llamada.
            let handle = unsafe {
                CreateNamedPipeW(
                    nombre.as_ptr(),
                    flags,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    MAX_CONEXIONES,
                    4096,
                    4096,
                    0,
                    &atributos,
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                let error = io::Error::last_os_error();
                if primera {
                    // Otro programa la ha creado antes (o ya hay otro agente): no se usa.
                    return Err(error);
                }
                if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) {
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
                return Err(error);
            }
            primera = false;
            let tuberia = Arc::new(Tuberia(handle));

            // Esperar a que alguien se conecte.
            // SAFETY: ConnectNamedPipe con OVERLAPPED; Tuberia::operar espera a que termine.
            let conectada = match tuberia.operar(|h, o| unsafe { ConnectNamedPipe(h, o) }) {
                Ok(_) => true,
                Err(e) => e.raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32),
            };
            if !conectada {
                continue;
            }

            let mut pid = 0;
            // SAFETY: handle conectado; solo rellena `pid`.
            unsafe { GetNamedPipeClientProcessId(tuberia.0, &mut pid) };
            match self.aceptar(pid) {
                Some(id) => {
                    let canal = self.clone();
                    std::thread::spawn(move || canal.leer_conexion(id, tuberia));
                }
                None => registro::escribir(&tf!(
                    "Conexión rechazada a la tubería del agente (proceso {pid})",
                    "Connection to the agent's pipe rejected (process {pid})"
                )),
            }
        }
    }

    /// ¿Es un proceso que ha lanzado este agente? Se espera un poco por si se conecta antes de que se anote.
    fn aceptar(&self, pid: u32) -> Option<u32> {
        let fin = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(id) = self.compartido.lock().ok().and_then(|mut c| c.esperados.remove(&pid)) {
                return Some(id);
            }
            if Instant::now() >= fin {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Tras el saludo, la conexión queda abierta para las órdenes y se le envían las que esperaban.
    fn saludado(&self, id: u32, tuberia: &Arc<Tuberia>) {
        let pendientes = {
            let Ok(mut c) = self.compartido.lock() else { return };
            c.conexiones.insert(id, tuberia.clone());
            c.pendientes.remove(&id).unwrap_or_default()
        };
        for linea in pendientes {
            let _ = tuberia.escribir(linea.as_bytes());
        }
    }

    fn leer_conexion(&self, id: u32, tuberia: Arc<Tuberia>) {
        let mut saludo = false;
        let mut acumulado: Vec<u8> = Vec::new();
        let mut buffer = [0u8; 4096];
        'conexion: while let Ok(n) = tuberia.leer(&mut buffer)
            && n > 0
        {
            acumulado.extend_from_slice(&buffer[..n as usize]);
            while let Some(fin) = acumulado.iter().position(|&b| b == b'\n') {
                let linea: Vec<u8> = acumulado.drain(..=fin).collect();
                let mensaje = std::str::from_utf8(&linea).ok().and_then(|t| leer_mensaje(t.trim_end()));
                match (saludo, mensaje) {
                    (false, Some(Mensaje::Hola { version, .. })) if version == PROTOCOLO => {
                        saludo = true;
                        self.saludado(id, &tuberia);
                    }
                    (false, Some(Mensaje::Hola { version, app })) => {
                        registro::escribir(&tf!(
                            "WinGestor {app} habla otra versión del protocolo ({version}, este icono: {PROTOCOLO}): \
                             se ignora",
                            "WinGestor {app} uses another protocol version ({version}, this icon: {PROTOCOLO}): \
                             ignored"
                        ));
                        break 'conexion;
                    }
                    (false, _) => {
                        registro::escribir(t!(
                            "Conexión a la tubería del agente sin saludo: se cierra",
                            "Connection to the agent's pipe without a greeting: closed"
                        ));
                        break 'conexion;
                    }
                    (true, Some(Mensaje::Evento(evento))) => self.meter(id, evento),
                    (true, _) => {}
                }
            }
            if acumulado.len() > MAX_LINEA {
                break;
            }
        }
        if let Ok(mut c) = self.compartido.lock() {
            c.conexiones.remove(&id);
        }
        self.meter(id, Evento::Terminado);
    }
}

/// `\\.\pipe\WinGestor.Agente.<sesión>`: una por sesión de Windows (cada usuario conectado tiene la suya).
pub fn nombre_tuberia() -> String {
    let mut sesion = 0;
    // SAFETY: solo rellena `sesion`.
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut sesion) };
    format!(r"\\.\pipe\WinGestor.Agente.{sesion}")
}

/// SID del usuario que ejecuta el agente ("S-1-5-21-…").
fn sid_actual() -> io::Result<String> {
    // SAFETY: llamadas a la API de Windows con buffers propios; el token y la cadena se liberan siempre.
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0u64; 64]; // 512 bytes, alineados para TOKEN_USER.
        let mut largo = 0u32;
        let bien =
            GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), (buffer.len() * 8) as u32, &mut largo);
        let error = io::Error::last_os_error();
        CloseHandle(token);
        if bien == 0 {
            return Err(error);
        }

        let usuario = &*(buffer.as_ptr() as *const TOKEN_USER);
        let mut texto = null_mut();
        if ConvertSidToStringSidW(usuario.User.Sid, &mut texto) == 0 {
            return Err(io::Error::last_os_error());
        }
        let largo = (0..).take_while(|&i| *texto.add(i) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(texto, largo));
        LocalFree(texto.cast());
        Ok(sid)
    }
}

pub struct Proceso {
    pub id: u32,
    hijo: Child,
    canal: Canal,
}

/// WinGestor.exe, junto a este .exe.
pub fn wingestor() -> std::path::PathBuf {
    util::carpeta_programa().join("WinGestor.exe")
}

/// WinGestor.Motor.exe, junto a este .exe: la comprobación en segundo plano.
pub fn motor() -> std::path::PathBuf {
    util::carpeta_programa().join("WinGestor.Motor.exe")
}

impl Proceso {
    /// Lanza `exe <argumentos>` (WinGestor.Motor.exe) y le permite conectarse a la tubería.
    pub fn lanzar(exe: &std::path::Path, argumentos: &[&str], id: u32, canal: &Canal) -> io::Result<Self> {
        let hijo = Command::new(exe)
            .args(argumentos)
            .current_dir(util::carpeta_programa())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        canal.esperar(hijo.id(), id);
        Ok(Self { id, hijo, canal: canal.clone() })
    }

    pub fn enviar(&self, orden: &str) {
        self.canal.enviar(self.id, orden);
    }

    /// ¿Ha terminado ya? (por si se cierra sin llegar a conectarse).
    pub fn ha_terminado(&mut self) -> bool {
        !matches!(self.hijo.try_wait(), Ok(None))
    }

    /// Espera a que termine, como mucho `limite`. True si ha terminado.
    pub fn esperar(&mut self, limite: Duration) -> bool {
        let fin = Instant::now() + limite;
        loop {
            if self.ha_terminado() {
                return true;
            }
            if Instant::now() >= fin {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Proceso {
    fn drop(&mut self) {
        self.canal.olvidar(self.id);
    }
}

enum Mensaje {
    Hola { version: u64, app: String },
    Evento(Evento),
}

fn leer_mensaje(linea: &str) -> Option<Mensaje> {
    let json: Value = serde_json::from_str(linea).ok()?;
    let texto = |clave: &str| json.get(clave).and_then(Value::as_str).unwrap_or_default().to_owned();
    match json.get("Tipo")?.as_str()? {
        "hola" => Some(Mensaje::Hola {
            version: json.get("Version").and_then(Value::as_u64).unwrap_or(0),
            app: texto("App"),
        }),
        "estado" => Some(Mensaje::Evento(Evento::Estado(texto("Texto")))),
        "aviso" => Some(Mensaje::Evento(Evento::Aviso {
            titulo: texto("Titulo"),
            texto: texto("Texto"),
            error: json.get("Error").and_then(Value::as_bool).unwrap_or(false),
        })),
        _ => None,
    }
}

/// Abre WinGestor.exe sin seguirlo (la ventana principal, el historial, los ajustes de la IA).
pub fn abrir(argumentos: &[&str]) {
    let _ = Command::new(wingestor()).args(argumentos).current_dir(util::carpeta_programa()).spawn();
}

#[cfg(test)]
mod pruebas {
    use std::fs::{File, OpenOptions};
    use std::io::{BufRead, BufReader, Read, Write};

    use super::*;

    #[test]
    fn mensajes() {
        assert!(matches!(
            leer_mensaje(r#"{"Tipo":"estado","Texto":"Buscando actualizaciones\u2026"}"#),
            Some(Mensaje::Evento(Evento::Estado(t))) if t == "Buscando actualizaciones…"
        ));
        assert!(matches!(
            leer_mensaje(r#"{"Tipo":"aviso","Titulo":"T","Texto":"x","Error":true}"#),
            Some(Mensaje::Evento(Evento::Aviso { error: true, .. }))
        ));
        assert!(matches!(
            leer_mensaje(r#"{"Tipo":"hola","Version":1,"App":"1.16.0"}"#),
            Some(Mensaje::Hola { version: 1, app }) if app == "1.16.0"
        ));
        assert!(leer_mensaje("no es json").is_none());
        assert!(leer_mensaje(r#"{"Tipo":"otro"}"#).is_none());
    }

    #[test]
    fn nombre_por_sesion() {
        assert!(nombre_tuberia().starts_with(r"\\.\pipe\WinGestor.Agente."));
    }

    /// Se conecta como cliente, reintentando mientras el servidor prepara la siguiente instancia.
    fn conectar(nombre: &str) -> File {
        let fin = Instant::now() + Duration::from_secs(10);
        loop {
            match OpenOptions::new().read(true).write(true).open(nombre) {
                Ok(f) => return f,
                Err(e) if Instant::now() >= fin => panic!("no se puede conectar a {nombre}: {e}"),
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }

    /// True si el servidor ha cerrado la conexión.
    fn cerrada(cliente: &mut File) -> bool {
        matches!(cliente.read(&mut [0u8; 1]), Ok(0) | Err(_))
    }

    fn esperar_evento(canal: &Canal, id: u32) -> Option<Evento> {
        let fin = Instant::now() + Duration::from_secs(5);
        while Instant::now() < fin {
            if let Some((_, evento)) = canal.sacar().into_iter().find(|(i, _)| *i == id) {
                return Some(evento);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }

    /// El canal de punta a punta: rechaza a quien no ha lanzado, exige el saludo con la versión del protocolo y
    /// lleva eventos y órdenes en los dos sentidos.
    #[test]
    fn canal_de_punta_a_punta() {
        let nombre = format!(r"\\.\pipe\WinGestor.Agente.prueba.{}", std::process::id());
        let canal = Canal::abrir_en(null_mut(), &nombre);
        let yo = std::process::id();

        // Un proceso que el agente no ha lanzado: se cierra la conexión.
        let mut ajeno = conectar(&nombre);
        assert!(cerrada(&mut ajeno), "debe rechazar procesos no lanzados por el agente");

        // Otra versión del protocolo: se cierra.
        canal.esperar(yo, 1);
        let mut viejo = conectar(&nombre);
        writeln!(viejo, r#"{{"Tipo":"hola","Version":999,"App":"vieja"}}"#).unwrap();
        assert!(cerrada(&mut viejo), "debe cerrar si la versión del protocolo no coincide");

        // Sin saludo: se cierra.
        canal.esperar(yo, 2);
        let mut sin_saludo = conectar(&nombre);
        writeln!(sin_saludo, r#"{{"Tipo":"estado","Texto":"x"}}"#).unwrap();
        assert!(cerrada(&mut sin_saludo), "debe cerrar si no empieza por el saludo");

        // Bien: la orden enviada antes de conectarse llega tras el saludo, y los eventos llegan al agente.
        canal.esperar(yo, 3);
        canal.enviar(3, "buscar");
        let mut cliente = conectar(&nombre);
        writeln!(cliente, r#"{{"Tipo":"hola","Version":{PROTOCOLO},"App":"prueba"}}"#).unwrap();
        let mut orden = String::new();
        BufReader::new(cliente.try_clone().unwrap()).read_line(&mut orden).unwrap();
        assert_eq!(orden.trim_end(), r#"{"Orden":"buscar"}"#);

        writeln!(cliente, r#"{{"Tipo":"estado","Texto":"Probando"}}"#).unwrap();
        assert!(matches!(esperar_evento(&canal, 3), Some(Evento::Estado(t)) if t == "Probando"));

        drop(cliente);
        assert!(matches!(esperar_evento(&canal, 3), Some(Evento::Terminado)));
    }
}
