//! `agente.log`: el mismo registro que escriben el icono y la ventana (con este mismo archivo) y que muestra el Historial.
//!
//! Escriben en él varios procesos (el icono, este motor, la ventana): el bloqueo con nombre
//! `Local\WinGestor.Registro` evita que dos lo roten o escriban a la vez.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

use crate::util::{self, ancho};

const MAXIMO: u64 = 1024 * 1024;

pub fn escribir(mensaje: &str) {
    // Las pruebas no escriben en el registro de verdad.
    if cfg!(test) {
        return;
    }
    // SAFETY: nombre terminado en cero; el bloqueo se suelta y se cierra antes de salir.
    let bloqueo =
        unsafe { CreateMutexW(null_mut(), 0, ancho(r"Local\WinGestor.Registro").as_ptr()) };
    // Si otro proceso lo tiene más de 2 s (no debería), se escribe igualmente. Abandonado = el otro se cerró
    // escribiendo: el bloqueo pasa a este.
    let tomado = !bloqueo.is_null()
        // SAFETY: handle válido.
        && matches!(unsafe { WaitForSingleObject(bloqueo, 2000) }, WAIT_OBJECT_0 | WAIT_ABANDONED);

    let carpeta = util::carpeta_datos();
    let _ = fs::create_dir_all(&carpeta);
    let archivo = carpeta.join("agente.log");
    if fs::metadata(&archivo).is_ok_and(|m| m.len() > MAXIMO) {
        let _ = fs::rename(&archivo, carpeta.join("agente.anterior.log"));
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&archivo) {
        let _ = write!(f, "{}  {mensaje}\r\n", util::fecha_hora(util::ahora()));
    }

    if !bloqueo.is_null() {
        // SAFETY: el handle es propio; solo se suelta si se tomó.
        unsafe {
            if tomado {
                ReleaseMutex(bloqueo);
            }
            CloseHandle(bloqueo);
        }
    }
}

/// Anota en el registro cualquier fallo inesperado (pánico) antes de que el agente se cierre, con dónde ocurrió.
pub fn anotar_fallos() {
    std::panic::set_hook(Box::new(|info| {
        let donde = info
            .location()
            .map(|l| format!(" ({}:{})", l.file(), l.line()))
            .unwrap_or_default();
        let que = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| t!("sin detalles", "no details").to_owned());
        escribir(&tf!(
            "Error inesperado en el motor{donde}: {que}",
            "Error: unexpected failure in the engine{donde}: {que}"
        ));
    }));
}
