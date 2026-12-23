//! Cliente del servicio de WinGestor (`src/WinGestor.Servicio`, cuenta SYSTEM): le pide que actualice los programas
//! de winget instalados para todo el equipo, sin avisos de UAC.
//!
//! Protocolo: el de `src/WinGestor.Servicio/src/protocolo.rs` (una petición JSON por línea, una respuesta por línea,
//! en PascalCase). Han de cambiar a la vez.

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::ptr::null;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, OPEN_EXISTING, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::System::IO::CancelIoEx;
use windows_sys::Win32::System::Pipes::{GetNamedPipeServerSessionId, WaitNamedPipeW};

use crate::claves::{Clave, Raiz, Vista};
use crate::registro;
use crate::util::ancho;

const TUBERIA: &str = r"\\.\pipe\WinGestor.Servicio";

/// Respuesta cuando SYSTEM no ve el programa: suele estar instalado solo para el usuario. Se actualiza entonces
/// como el usuario, sin permisos (el servicio devuelve exactamente este texto).
pub const ERROR_NO_INSTALADO: &str = "el servicio solo actualiza programas que ya están instalados";

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct Peticion<'a> {
    accion: &'a str,
    id: Option<&'a str>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Respuesta {
    ok: bool,
    error: Option<String>,
    version: Option<String>,
}

/// True si el servicio está registrado en Windows (aunque esté detenido).
pub fn instalado() -> bool {
    Clave::abrir(
        Raiz::Equipo,
        r"SYSTEM\CurrentControlSet\Services\WinGestor",
        Vista::Predeterminada,
    )
    .is_some()
}

/// Versión del servicio si responde, o None si no está instalado o no está en marcha (se recuerda 2 minutos).
pub fn version() -> Option<String> {
    static CACHE: Mutex<Option<(Instant, Option<String>)>> = Mutex::new(None);
    if let Ok(cache) = CACHE.lock()
        && let Some((cuando, version)) = cache.as_ref()
        && cuando.elapsed() < Duration::from_secs(120)
    {
        return version.clone();
    }
    let version = if instalado() {
        match enviar(
            &Peticion {
                accion: "version",
                id: None,
            },
            Duration::from_secs(10),
        ) {
            Ok(r) if r.ok => r.version,
            Ok(_) => None,
            Err(e) => {
                registro::escribir(&tf!(
                    "Servicio de WinGestor no disponible: {e}",
                    "WinGestor service not available: {e}"
                ));
                None
            }
        }
    } else {
        None
    };
    if let Ok(mut cache) = CACHE.lock() {
        *cache = Some((Instant::now(), version.clone()));
    }
    version
}

pub fn disponible() -> bool {
    version().is_some()
}

/// Pide al servicio que actualice un paquete de winget ya instalado.
pub fn actualizar(id: &str) -> Result<(), String> {
    let r = enviar(
        &Peticion {
            accion: "actualizar",
            id: Some(id),
        },
        Duration::from_secs(70 * 60),
    )?;
    if r.ok {
        Ok(())
    } else {
        Err(r.error.unwrap_or_else(|| {
            t!("error desconocido del servicio", "unknown service error").to_owned()
        }))
    }
}

fn enviar(peticion: &Peticion, limite: Duration) -> Result<Respuesta, String> {
    let nombre = ancho(TUBERIA);
    // SAFETY: nombre terminado en cero.
    unsafe { WaitNamedPipeW(nombre.as_ptr(), 3000) };
    // Identificación: el servicio puede saber qué usuario pide cada cosa (lo anota en su registro), pero no actuar
    // en su nombre.
    // SAFETY: nombre terminado en cero; el handle pasa a un File que lo cierra.
    let handle = unsafe {
        CreateFileW(
            nombre.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            null(),
            OPEN_EXISTING,
            SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(tf!(
            "no se pudo conectar con el servicio: {}",
            "could not connect to the service: {}",
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: handle válido recién abierto; File lo cierra al soltarlo.
    let tuberia = unsafe { File::from_raw_handle(handle as _) };

    // Los servicios corren en la sesión 0. Si quien atiende la tubería está en otra sesión, es un programa de usuario
    // haciéndose pasar por el servicio: no se le pide nada.
    let mut sesion = u32::MAX;
    // SAFETY: handle de la tubería válido; `sesion` la rellena Windows.
    if unsafe { GetNamedPipeServerSessionId(tuberia.as_raw_handle() as HANDLE, &mut sesion) } == 0
        || sesion != 0
    {
        return Err(t!(
            "la tubería del servicio no la atiende el servicio de Windows",
            "the service pipe is not served by the Windows service"
        )
        .to_owned());
    }

    let mut linea = serde_json::to_string(peticion).map_err(|e| e.to_string())?;
    linea.push('\n');
    (&tuberia).write_all(linea.as_bytes()).map_err(|e| {
        tf!(
            "no se pudo hablar con el servicio: {e}",
            "could not talk to the service: {e}"
        )
    })?;

    // La respuesta se lee en otro hilo para poder dejar de esperar al pasar el límite.
    let lector = tuberia.try_clone().map_err(|e| e.to_string())?;
    let (enviar, recibir) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut respuesta = String::new();
        let leido = BufReader::new(lector).read_line(&mut respuesta);
        let _ = enviar.send(leido.map(|_| respuesta));
    });
    match recibir.recv_timeout(limite) {
        Ok(Ok(respuesta)) if !respuesta.trim().is_empty() => serde_json::from_str(respuesta.trim())
            .map_err(|e| {
                tf!(
                    "respuesta del servicio no válida: {e}",
                    "invalid response from the service: {e}"
                )
            }),
        Ok(Ok(_)) => Err(t!(
            "el servicio ha cerrado la conexión",
            "the service closed the connection"
        )
        .to_owned()),
        Ok(Err(e)) => Err(tf!(
            "el servicio ha cerrado la conexión: {e}",
            "the service closed the connection: {e}"
        )),
        Err(_) => {
            // SAFETY: handle válido mientras viva `tuberia`; cancela la lectura pendiente del otro hilo.
            unsafe { CancelIoEx(tuberia.as_raw_handle() as HANDLE, null()) };
            Err(tf!(
                "el servicio no ha respondido en {} minutos",
                "the service did not respond within {} minutes",
                limite.as_secs() / 60
            ))
        }
    }
}
