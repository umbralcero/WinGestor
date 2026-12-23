//! Ayudante con permisos de administrador mientras la ventana de WinGestor está abierta: un único aviso de UAC al
//! abrirla (solo si el servicio de WinGestor no está instalado) y ninguno más al actualizar programas instalados para
//! todo el equipo.
//!
//! La ventana y su motor siguen sin privilegios (pip, npm, PowerShell y los programas del usuario se actualizan con
//! sus permisos normales, y los programas que se vuelven a abrir no lo hacen como administrador). Solo las
//! actualizaciones de winget de todo el equipo se le piden al ayudante (`WinGestor.Motor.exe --ayudante`), por una
//! tubería con nombre:
//!  - nombre aleatorio en cada arranque, accesible solo para el usuario de la ventana;
//!  - el ayudante la crea (nadie puede crearla antes: `FILE_FLAG_FIRST_PIPE_INSTANCE`), solo atiende al proceso que lo
//!    lanzó (comprueba su PID) y se cierra con él; el que lo lanzó comprueba que quien atiende es el ayudante;
//!  - solo sabe actualizar paquetes de winget ya instalados o volver a una versión anterior, con Ids validados.

use std::path::Path;
use std::ptr::null_mut;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use regex::Regex;
use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_CANCELLED, GetLastError, HANDLE, LocalFree, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, GetProcessId, INFINITE, OpenProcess, OpenProcessToken,
    PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::fuentes::winget;
use crate::registro;
use crate::tuberia::Tuberia;
use crate::util::{self, ancho};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Peticion {
    id: String,
    source: String,
    /// Para volver a una versión anterior (None = actualizar a la última).
    version: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Respuesta {
    ok: bool,
    error: Option<String>,
}

fn patron_tuberia() -> Regex {
    Regex::new(r"^WinGestor\.Ayudante\.[0-9a-f]{32}$").expect("patrón válido")
}

/// Ids de winget: "Editor.Programa", con puntos, guiones, "+" y "_".
pub fn id_valido(id: &str) -> bool {
    Regex::new(r"^[A-Za-z0-9][A-Za-z0-9.+_-]{0,127}$")
        .expect("patrón válido")
        .is_match(id)
}

// ------------------------------------------------------------------ Lado del motor de la ventana (cliente)

pub struct Ayudante {
    tuberia: Tuberia,
    /// Una petición a la vez; guarda lo que se ha leído de más.
    lectura: Mutex<Vec<u8>>,
}

impl Ayudante {
    /// Lanza el ayudante (aquí sale el aviso de UAC) y se conecta a él. El error explica por qué no está disponible.
    pub fn lanzar() -> Result<Ayudante, String> {
        let nombre = format!("WinGestor.Ayudante.{}", util::aleatorio());
        let sid = sid_propio().ok_or(t!(
            "no se pudo saber la cuenta de este usuario",
            "could not identify this user's account"
        ))?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let parametros = format!("--ayudante {} {nombre} {sid}", std::process::id());
        let proceso = elevado(&exe, &parametros).map_err(|error| {
            if error == ERROR_CANCELLED {
                registro::escribir(t!(
                    "Ayudante de administrador: aviso de UAC rechazado",
                    "Administrator helper: UAC prompt declined"
                ));
                t!(
                    "no se aceptó el aviso de permisos al abrir WinGestor",
                    "the permission prompt was declined when WinGestor opened"
                )
                .to_owned()
            } else {
                tf!(
                    "no se pudo lanzar el ayudante de administrador (error {error})",
                    "could not start the administrator helper (error {error})"
                )
            }
        })?;
        // SAFETY: handle del proceso lanzado.
        let pid = unsafe { GetProcessId(proceso.0) };

        // Windows puede tardar en mostrar el aviso y el usuario en aceptarlo; ya aceptado, el ayudante crea la tubería.
        let limite = Instant::now() + Duration::from_secs(5 * 60);
        let ruta = format!(r"\\.\pipe\{nombre}");
        loop {
            if let Some(tuberia) = Tuberia::abrir(&ruta, 500) {
                if tuberia.pid_servidor() != Some(pid) {
                    registro::escribir(t!(
                        "Ayudante de administrador: la tubería no la atiende el ayudante \
                             lanzado",
                        "Administrator helper: the pipe is not served by the helper that was \
                             started"
                    ));
                    return Err(t!(
                        "no se pudo conectar con el ayudante de administrador",
                        "could not connect to the administrator helper"
                    )
                    .to_owned());
                }
                registro::escribir(t!(
                    "Ayudante de administrador conectado",
                    "Administrator helper connected"
                ));
                return Ok(Ayudante {
                    tuberia,
                    lectura: Mutex::new(Vec::new()),
                });
            }
            // SAFETY: handle propio.
            let vivo = unsafe { WaitForSingleObject(proceso.0, 0) } == WAIT_TIMEOUT;
            if !vivo || Instant::now() > limite {
                let motivo = t!(
                    "no se pudo conectar con el ayudante de administrador",
                    "could not connect to the administrator helper"
                )
                .to_owned();
                registro::escribir(&tf!(
                    "Ayudante de administrador: {motivo}",
                    "Administrator helper: {motivo}"
                ));
                return Err(motivo);
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    fn pedir(&self, id: &str, origen: &str, version: Option<&str>) -> Result<(), String> {
        let mut lectura = self.lectura.lock().unwrap_or_else(|e| e.into_inner());
        let peticion = Peticion {
            id: id.to_owned(),
            source: origen.to_owned(),
            version: version.map(str::to_owned),
        };
        let cerrado = || {
            t!(
                "el ayudante de administrador se ha cerrado",
                "the administrator helper has closed"
            )
            .to_owned()
        };
        self.tuberia
            .enviar(&serde_json::to_value(&peticion).map_err(|e| e.to_string())?)
            .map_err(|_| cerrado())?;
        let linea = leer_linea(&self.tuberia, &mut lectura).ok_or_else(cerrado)?;
        let respuesta: Respuesta = serde_json::from_str(&linea).map_err(|_| cerrado())?;
        if respuesta.ok {
            Ok(())
        } else {
            Err(respuesta
                .error
                .unwrap_or_else(|| t!("error desconocido", "unknown error").to_owned()))
        }
    }
}

impl winget::Elevado for Ayudante {
    fn actualizar(&self, id: &str, origen: &str) -> Result<(), String> {
        self.pedir(id, origen, None)
    }

    fn instalar_version(&self, id: &str, origen: &str, version: &str) -> Result<(), String> {
        self.pedir(id, origen, Some(version))
    }
}

/// Lee una línea (sin el salto), guardando en `pendiente` lo que llegue de más.
fn leer_linea(tuberia: &Tuberia, pendiente: &mut Vec<u8>) -> Option<String> {
    let mut buffer = [0u8; 4096];
    loop {
        if let Some(fin) = pendiente.iter().position(|b| *b == b'\n') {
            let linea: Vec<u8> = pendiente.drain(..=fin).collect();
            return Some(String::from_utf8_lossy(&linea).trim().to_owned());
        }
        let n = tuberia.leer(&mut buffer).ok()?;
        if n == 0 || pendiente.len() > 64 * 1024 {
            return None;
        }
        pendiente.extend_from_slice(&buffer[..n as usize]);
    }
}

pub struct Proceso(HANDLE);

impl Proceso {
    /// Espera a que termine y devuelve su código.
    pub fn esperar(&self) -> u32 {
        let mut codigo = 0;
        // SAFETY: handle propio y variable propia.
        unsafe {
            WaitForSingleObject(self.0, INFINITE);
            GetExitCodeProcess(self.0, &mut codigo);
        }
        codigo
    }
}

/// Lanza un programa como administrador (con el aviso de UAC). Si falla, el código de error de Windows.
pub fn elevado(exe: &Path, parametros: &str) -> Result<Proceso, u32> {
    let (exe, parametros, verbo) = (ancho(exe), ancho(parametros), ancho("runas"));
    // SAFETY: estructura y cadenas propias que viven durante la llamada; el handle pasa a ser de Proceso.
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
        info.lpVerb = verbo.as_ptr();
        info.lpFile = exe.as_ptr();
        info.lpParameters = parametros.as_ptr();
        info.nShow = SW_HIDE;
        if ShellExecuteExW(&mut info) == 0 {
            return Err(GetLastError());
        }
        Ok(Proceso(info.hProcess))
    }
}

impl Drop for Proceso {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: handle propio.
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// SID del usuario de este proceso ("S-1-5-21-…").
fn sid_propio() -> Option<String> {
    // SAFETY: token de este proceso; búferes propios; la cadena de ConvertSidToStringSidW se libera con LocalFree.
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let token = Proceso(token);
        let mut largo = 0;
        GetTokenInformation(token.0, TokenUser, null_mut(), 0, &mut largo);
        let mut buffer = vec![0u64; (largo as usize).div_ceil(8)];
        if GetTokenInformation(
            token.0,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            largo,
            &mut largo,
        ) == 0
        {
            return None;
        }
        let usuario = &*(buffer.as_ptr().cast::<TOKEN_USER>());
        let mut texto: *mut u16 = null_mut();
        if ConvertSidToStringSidW(usuario.User.Sid, &mut texto) == 0 {
            return None;
        }
        let mut n = 0;
        while *texto.add(n) != 0 {
            n += 1;
        }
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(texto, n));
        LocalFree(texto.cast());
        Some(sid)
    }
}

// ------------------------------------------------------------------ Lado del ayudante (servidor, con permisos)

/// Lo que ejecuta `WinGestor.Motor.exe --ayudante <pid> <tubería> <sid>` con permisos de administrador.
pub fn servir(argumentos: &[String]) -> i32 {
    let [pid, nombre, sid] = argumentos else {
        return 2;
    };
    let Ok(pid) = pid.parse::<u32>() else {
        return 2;
    };
    let sid_valido = Regex::new(r"^S-1-[0-9]+(-[0-9]+){1,14}$").expect("patrón válido");
    if !patron_tuberia().is_match(nombre) || !sid_valido.is_match(sid) {
        return 2;
    }
    // SAFETY: OpenProcess para esperar a que termine; el handle vive hasta el final del proceso.
    let padre = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if padre.is_null() {
        return 3; // La ventana ya se ha cerrado.
    }
    let padre = Proceso(padre);
    let Some(yo) = sid_propio() else {
        return 2;
    };

    // Solo el usuario de la ventana puede conectarse (leer y escribir; no crear más instancias), y el propio ayudante.
    let sddl = format!("D:P(A;;0x0012019b;;;{sid})(A;;GA;;;{yo})");
    let tuberia = match Tuberia::crear(&format!(r"\\.\pipe\{nombre}"), &sddl) {
        Ok(t) => t,
        Err(e) => {
            registro::escribir(&tf!(
                "Ayudante: no se pudo crear la tubería ({e})",
                "Helper: could not create the pipe ({e})"
            ));
            return 4;
        }
    };
    if !tuberia.esperar_cliente(Some(padre.0)) {
        return 0;
    }
    if tuberia.pid_cliente() != Some(pid) {
        registro::escribir(&tf!(
            "Ayudante: conexión rechazada de un proceso que no es la ventana (PID {})",
            "Helper: rejected a connection from a process that is not the window (PID {})",
            tuberia.pid_cliente().unwrap_or_default()
        ));
        return 4;
    }

    // Se cierra con la ventana aunque esté a mitad de algo (el instalador en marcha termina por su cuenta).
    let espera = padre.0 as usize;
    std::thread::spawn(move || {
        // SAFETY: el handle vive hasta el final del proceso (no se cierra antes de salir).
        unsafe { WaitForSingleObject(espera as HANDLE, INFINITE) };
        registro::escribir(t!(
            "Ayudante de administrador cerrado",
            "Administrator helper closed"
        ));
        std::process::exit(0);
    });

    registro::escribir(&tf!(
        "Ayudante de administrador en marcha para la ventana {pid}",
        "Administrator helper running for window {pid}"
    ));
    if let Some(error) = winget::usar_modulo_de_equipo() {
        registro::escribir(&tf!("Ayudante: {error}", "Helper: {error}"));
    }
    tuberia.leer_lineas(|linea| {
        let respuesta = match atender(linea) {
            Ok(()) => Respuesta {
                ok: true,
                error: None,
            },
            Err(e) => Respuesta {
                ok: false,
                error: Some(e),
            },
        };
        if let Ok(valor) = serde_json::to_value(&respuesta) {
            let _ = tuberia.enviar(&valor);
        }
    });
    registro::escribir(t!(
        "Ayudante de administrador cerrado",
        "Administrator helper closed"
    ));
    0
}

fn atender(linea: &str) -> Result<(), String> {
    let peticion: Peticion = serde_json::from_str(linea)
        .map_err(|_| t!("petición no válida", "invalid request").to_owned())?;
    if !id_valido(&peticion.id) || peticion.source != "winget" {
        return Err(t!("petición no válida", "invalid request").to_owned());
    }
    match peticion.version.as_deref() {
        Some(version) => {
            registro::escribir(&tf!(
                "Ayudante: volviendo a {} {version}",
                "Helper: going back to {} {version}",
                peticion.id
            ));
            winget::instalar_version(&peticion.id, &peticion.source, version)
        }
        None => {
            registro::escribir(&tf!(
                "Ayudante: actualizando {}",
                "Helper: updating {}",
                peticion.id
            ));
            winget::actualizar_id(&peticion.id, &peticion.source)
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn valida_lo_que_recibe() {
        assert!(id_valido("OBSProject.OBSStudio"));
        assert!(id_valido("Notepad++.Notepad++"));
        assert!(!id_valido("x; Remove-Item C:\\"));
        assert!(!id_valido(""));
        assert!(patron_tuberia().is_match("WinGestor.Ayudante.0123456789abcdef0123456789abcdef"));
        assert!(!patron_tuberia().is_match("WinGestor.Agente.1"));
        assert_eq!(servir(&["1".into(), "otra".into(), "S-1-5-21-1".into()]), 2);
        assert!(sid_propio().is_some_and(|s| s.starts_with("S-1-")));
    }

    #[test]
    fn peticiones_como_las_de_la_version_anterior() {
        let p: Peticion =
            serde_json::from_str(r#"{"Id":"Git.Git","Source":"winget","Version":null}"#).unwrap();
        assert_eq!(p.id, "Git.Git");
        assert!(atender(r#"{"Id":"x y","Source":"winget"}"#).is_err());
        assert!(atender(r#"{"Id":"Git.Git","Source":"msstore"}"#).is_err());
    }
}
