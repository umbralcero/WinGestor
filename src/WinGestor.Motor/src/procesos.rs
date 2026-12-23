//! Ejecutar herramientas de línea de comandos (pwsh, pip, npm, winget) sin ventana, con límite de tiempo, y
//! capturar lo que escriben.
//!
//! - Los argumentos se pasan uno a uno (sin pasar por la consola): un nombre de paquete no puede inyectar órdenes.
//! - Cada proceso va en un objeto de trabajo de Windows: si se pasa de tiempo se termina junto con todo lo que haya
//!   lanzado (un instalador colgado, p. ej.). Sin límite, algo retenido por un antivirus dejaría el motor parado.
//! - Los scripts de PowerShell y de Python se escriben en archivos temporales legibles (.ps1, .py) que se borran al
//!   terminar: nada de -EncodedCommand (Base64), que es como el malware oculta lo que ejecuta.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::null;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use regex::Regex;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, WaitForSingleObject};

use crate::claves::{self, Clave, Raiz, Vista};
use crate::util;

/// Límite para consultas (listar, buscar, calcular planes): si se pasa, algo se ha colgado.
pub const CONSULTA: Duration = Duration::from_secs(10 * 60);

/// Límite para instalaciones (pueden descargar varios GB, como torch con CUDA).
pub const INSTALACION: Duration = Duration::from_secs(60 * 60);

pub struct Salida {
    pub codigo: i32,
    pub salida: String,
    pub errores: String,
}

impl Salida {
    pub fn exito(&self) -> bool {
        self.codigo == 0
    }

    /// Primera línea útil del error, para mostrarla al usuario.
    pub fn resumen_error(&self) -> String {
        let errores = decodificar_clixml(&self.errores);
        errores
            .lines()
            .chain(self.salida.lines())
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map_or_else(
                || tf!("código de salida {}", "exit code {}", self.codigo),
                str::to_owned,
            )
    }
}

/// Por qué no se pudo ejecutar.
#[derive(Debug)]
pub enum Fallo {
    /// La herramienta no está instalada (no se encontró el .exe).
    NoEncontrado(String),
    /// Se pasó del límite de tiempo y se ha terminado.
    Limite(String),
    Otro(String),
}

impl std::fmt::Display for Fallo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fallo::NoEncontrado(m) | Fallo::Limite(m) | Fallo::Otro(m) => f.write_str(m),
        }
    }
}

impl From<Fallo> for String {
    fn from(fallo: Fallo) -> Self {
        fallo.to_string()
    }
}

/// Ejecuta `exe` y espera a que termine (como mucho `limite`).
pub fn ejecutar<S: AsRef<std::ffi::OsStr>>(
    exe: impl AsRef<Path>,
    argumentos: &[S],
    limite: Duration,
    carpeta: Option<&Path>,
) -> Result<Salida, Fallo> {
    lanzar(exe.as_ref(), argumentos, limite, carpeta, Stdio::null())
}

/// Como [`ejecutar`], con `entrada` como entrada estándar. Se le pasa desde un archivo temporal propio (como
/// `programa < archivo`), no por una tubería: así no hay una conversación con el proceso por su entrada y su salida.
pub fn ejecutar_con_entrada<S: AsRef<std::ffi::OsStr>>(
    exe: impl AsRef<Path>,
    argumentos: &[S],
    limite: Duration,
    carpeta: Option<&Path>,
    entrada: &[u8],
) -> Result<Salida, Fallo> {
    let archivo = Temporal::crear("txt", entrada)?;
    let lectura = fs::File::open(archivo.ruta()).map_err(|e| {
        Fallo::Otro(tf!(
            "no se pudo abrir un archivo temporal: {e}",
            "could not open a temporary file: {e}"
        ))
    })?;
    lanzar(
        exe.as_ref(),
        argumentos,
        limite,
        carpeta,
        Stdio::from(lectura),
    )
}

fn lanzar<S: AsRef<std::ffi::OsStr>>(
    exe: &Path,
    argumentos: &[S],
    limite: Duration,
    carpeta: Option<&Path>,
    entrada: Stdio,
) -> Result<Salida, Fallo> {
    let nombre = exe
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let mut orden = Command::new(exe);
    orden
        .args(argumentos)
        .stdin(entrada)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("PYTHONIOENCODING", "utf-8")
        .env("NO_COLOR", "1")
        .creation_flags(CREATE_NO_WINDOW);
    if let Some(carpeta) = carpeta {
        orden.current_dir(carpeta);
    }

    let mut hijo = orden.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => {
            Fallo::NoEncontrado(tf!("no se encontró {nombre}", "{nombre} was not found"))
        }
        _ => Fallo::Otro(tf!(
            "no se pudo iniciar {nombre}: {e}",
            "could not start {nombre}: {e}"
        )),
    })?;
    let grupo = Grupo::con(hijo.as_raw_handle() as HANDLE);

    let leer = |flujo: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut flujo) = flujo {
                let _ = flujo.read_to_end(&mut bytes);
            }
            bytes
        })
    };
    let salida = leer(
        hijo.stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );
    let errores = leer(
        hijo.stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );

    let fin = Instant::now() + limite;
    loop {
        // SAFETY: el handle del proceso es válido mientras viva `hijo`.
        if unsafe { WaitForSingleObject(hijo.as_raw_handle() as HANDLE, 250) } == WAIT_OBJECT_0 {
            break;
        }
        if Instant::now() >= fin {
            match &grupo {
                Some(grupo) => grupo.terminar(),
                None => {
                    let _ = hijo.kill();
                }
            }
            let _ = hijo.wait();
            return Err(Fallo::Limite(tf!(
                "{nombre} no ha respondido en {} minutos y se ha cerrado",
                "{nombre} did not respond within {} minutes and was closed",
                limite.as_secs() / 60
            )));
        }
    }
    let codigo = hijo.wait().ok().and_then(|e| e.code()).unwrap_or(-1);

    // Si un proceso que lanzó sigue vivo con la salida abierta, no se espera por él indefinidamente.
    let esperar = |hilo: std::thread::JoinHandle<Vec<u8>>| {
        let limite = Instant::now() + Duration::from_secs(30);
        while !hilo.is_finished() && Instant::now() < limite {
            std::thread::sleep(Duration::from_millis(20));
        }
        if hilo.is_finished() {
            hilo.join().unwrap_or_default()
        } else {
            Vec::new()
        }
    };
    Ok(Salida {
        codigo,
        salida: String::from_utf8_lossy(&esperar(salida)).into_owned(),
        errores: String::from_utf8_lossy(&esperar(errores)).into_owned(),
    })
}

/// Como [`ejecutar`], pero None si la herramienta no está instalada.
pub fn probar<S: AsRef<std::ffi::OsStr>>(
    exe: impl AsRef<Path>,
    argumentos: &[S],
) -> Option<Salida> {
    ejecutar(exe, argumentos, CONSULTA, None).ok()
}

/// Ruta completa de un ejecutable buscándolo en el PATH.
pub fn en_path(archivo: &str) -> Option<PathBuf> {
    std::env::var("PATH")
        .ok()?
        .split(';')
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(|d| Path::new(d).join(archivo))
        .find(|p| p.is_file())
}

/// Archivo temporal propio con creación exclusiva (nadie puede haberlo preparado antes) que se borra al soltarlo.
pub struct Temporal(PathBuf);

impl Temporal {
    pub fn crear(extension: &str, contenido: &[u8]) -> Result<Self, Fallo> {
        let carpeta = util::variable("TEMP").unwrap_or_else(std::env::temp_dir);
        let ruta = carpeta.join(format!("WinGestor-{}.{extension}", util::aleatorio()));
        let mut archivo = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&ruta)
            .map_err(|e| {
                Fallo::Otro(tf!(
                    "no se pudo crear un archivo temporal: {e}",
                    "could not create a temporary file: {e}"
                ))
            })?;
        archivo.write_all(contenido).map_err(|e| {
            Fallo::Otro(tf!(
                "no se pudo escribir un archivo temporal: {e}",
                "could not write a temporary file: {e}"
            ))
        })?;
        Ok(Self(ruta))
    }

    pub fn ruta(&self) -> &Path {
        &self.0
    }
}

impl Drop for Temporal {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Ejecuta un script en PowerShell 7 desde un .ps1 temporal y legible. Los errores salen como texto (sin esto
/// PowerShell los serializa en CLIXML). Tampoco hace falta -ExecutionPolicy Bypass: los scripts creados en el propio
/// equipo se pueden ejecutar con la directiva por defecto (RemoteSigned).
pub fn powershell(script: &str, limite: Duration) -> Result<Salida, Fallo> {
    let completo = format!(
        "$ErrorActionPreference = 'Stop'\n[Console]::OutputEncoding = [Text.Encoding]::UTF8\n\
         $ProgressPreference = 'SilentlyContinue'\ntry {{\n{script}\n}} catch {{\n\
         \x20   [Console]::Error.WriteLine($_.Exception.Message)\n    exit 1\n}}\n"
    );
    let mut bytes = vec![0xEF, 0xBB, 0xBF]; // UTF-8 con BOM: así lo lee bien también Windows PowerShell.
    bytes.extend_from_slice(completo.as_bytes());
    let archivo = Temporal::crear("ps1", &bytes)?;
    let ruta = archivo.ruta().to_string_lossy().into_owned();
    ejecutar(
        "pwsh.exe",
        &["-NoProfile", "-NonInteractive", "-File", &ruta],
        limite,
        None,
    )
    .map_err(|f| match f {
        Fallo::NoEncontrado(_) => Fallo::NoEncontrado(
            t!(
                "No se encontró PowerShell 7 (pwsh.exe).",
                "PowerShell 7 (pwsh.exe) was not found."
            )
            .to_owned(),
        ),
        otro => otro,
    })
}

/// Ejecuta un script de Python desde un .py temporal, en modo aislado (-I: sin la carpeta del script, sin
/// PYTHONPATH ni los módulos del usuario en la ruta de búsqueda).
pub fn python(python: &Path, script: &str) -> Result<Salida, Fallo> {
    let archivo = Temporal::crear("py", script.as_bytes())?;
    let ruta = archivo.ruta().to_string_lossy().into_owned();
    ejecutar(python, &["-I", &ruta], CONSULTA, None)
}

/// Escapa un valor para meterlo entre comillas simples en PowerShell.
pub fn ps_comillas(valor: &str) -> String {
    format!("'{}'", valor.replace('\'', "''"))
}

/// PowerShell, cuando su salida está redirigida, puede escribir los errores serializados ("#< CLIXML" + XML).
/// Se extrae el texto del último mensaje, que es el que explica el error.
fn decodificar_clixml(error: &str) -> String {
    if !error.starts_with("#< CLIXML") {
        return error.to_owned();
    }
    static CADENA: OnceLock<Regex> = OnceLock::new();
    static ESCAPE: OnceLock<Regex> = OnceLock::new();
    static COLOR: OnceLock<Regex> = OnceLock::new();
    let cadena = CADENA.get_or_init(|| Regex::new(r#"(?s)<S S="Error">(.*?)</S>"#).unwrap());
    let escape = ESCAPE.get_or_init(|| Regex::new("_x([0-9A-Fa-f]{4})_").unwrap());
    let color = COLOR.get_or_init(|| Regex::new(r"\x1B\[[0-9;]*m").unwrap());

    let texto: String = cadena
        .captures_iter(error)
        .map(|c| c[1].to_owned())
        .collect();
    let texto = escape.replace_all(&texto, |c: &regex::Captures| {
        u32::from_str_radix(&c[1], 16)
            .ok()
            .and_then(char::from_u32)
            .map(String::from)
            .unwrap_or_default()
    });
    let texto = texto
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&");
    let texto = color.replace_all(&texto, "");
    texto
        .lines()
        .map(|l| l.trim().trim_start_matches('|').trim())
        .rfind(|l| !l.is_empty() && !l.chars().all(|c| c == '~') && !l.ends_with(':'))
        .map_or_else(|| texto.to_string(), str::to_owned)
}

/// Rehace el PATH con el del sistema y el del usuario. Si msiexec ha relanzado el icono tras actualizar, el PATH
/// que hereda no trae WindowsApps (los alias de winget y de pwsh de la Store).
pub fn refrescar_path() {
    let equipo = Clave::abrir(
        Raiz::Equipo,
        r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        Vista::Predeterminada,
    )
    .and_then(|c| c.texto("Path"))
    .unwrap_or_default();
    let usuario = Clave::abrir(Raiz::Usuario, "Environment", Vista::Predeterminada)
        .and_then(|c| c.texto("Path"))
        .unwrap_or_default();
    let actual = std::env::var("PATH").unwrap_or_default();
    let apps = util::variable("LOCALAPPDATA").map(|l| {
        l.join(r"Microsoft\WindowsApps")
            .to_string_lossy()
            .into_owned()
    });

    let mut vistas: Vec<String> = Vec::new();
    let todas = claves::expandir(&format!("{equipo};{usuario}"));
    let extra = actual
        .split(';')
        .filter(|p| p.to_lowercase().contains("windowsapps"))
        .map(str::to_owned);
    for parte in todas.split(';').map(str::to_owned).chain(extra).chain(apps) {
        if !parte.is_empty() && !vistas.iter().any(|v| util::igual(v, &parte)) {
            vistas.push(parte);
        }
    }
    // SAFETY: se llama al principio, antes de lanzar hilos.
    unsafe { std::env::set_var("PATH", vistas.join(";")) };
}

/// Objeto de trabajo de Windows con el proceso y todo lo que lance, para poder terminarlos juntos.
struct Grupo(HANDLE);

impl Grupo {
    fn con(proceso: HANDLE) -> Option<Self> {
        // SAFETY: objeto de trabajo sin nombre; el proceso es válido mientras viva el hijo.
        unsafe {
            let grupo = CreateJobObjectW(null(), null());
            if grupo.is_null() {
                return None;
            }
            if AssignProcessToJobObject(grupo, proceso) == 0 {
                CloseHandle(grupo);
                return None;
            }
            Some(Self(grupo))
        }
    }

    fn terminar(&self) {
        // SAFETY: el objeto de trabajo es válido mientras viva `self`.
        unsafe { TerminateJobObject(self.0, 1) };
    }
}

impl Drop for Grupo {
    fn drop(&mut self) {
        // SAFETY: lo creó CreateJobObjectW.
        unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn ejecuta_y_captura() {
        let s = ejecutar(
            "cmd.exe",
            &["/c", "echo hola& echo error 1>&2& exit 3"],
            CONSULTA,
            None,
        )
        .unwrap();
        assert_eq!(s.codigo, 3);
        assert_eq!(s.salida.trim(), "hola");
        assert_eq!(s.resumen_error(), "error");
    }

    #[test]
    fn no_encontrado() {
        assert!(matches!(
            ejecutar("no-existe-123.exe", &[] as &[&str], CONSULTA, None),
            Err(Fallo::NoEncontrado(_))
        ));
    }

    #[test]
    fn limite_de_tiempo() {
        let r = ejecutar(
            "cmd.exe",
            &["/c", "ping -n 30 127.0.0.1 >nul"],
            Duration::from_secs(1),
            None,
        );
        assert!(matches!(r, Err(Fallo::Limite(_))));
    }

    #[test]
    fn comillas_de_powershell() {
        assert_eq!(ps_comillas("O'Neil"), "'O''Neil'");
    }

    #[test]
    fn clixml() {
        let e = "#< CLIXML\r\n<Objs><S S=\"Error\">Algo fall_x00F3__x000D__x000A_</S></Objs>";
        assert_eq!(decodificar_clixml(e), "Algo falló");
    }
}
