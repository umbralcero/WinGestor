//! Registro del servicio en `Program Files\WinGestor Servicio\registro\servicio.log`.
//!
//! No va en ProgramData a propósito: ahí cualquier usuario puede crear carpetas, y si alguien creara la carpeta
//! antes que el servicio podría convertir el archivo de registro en un enlace a un archivo de Windows, que
//! SYSTEM escribiría o movería al rotar el registro (una vía conocida para conseguir permisos de SYSTEM). En
//! Program Files los usuarios no pueden crear ni cambiar nada.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::{seguridad, sistema};

static CONSOLA: AtomicBool = AtomicBool::new(false);
static CERROJO: Mutex<()> = Mutex::new(());

/// Modo de pruebas (`--consola`): el registro también se muestra en pantalla.
pub fn activar_consola() {
    CONSOLA.store(true, Ordering::Relaxed);
}

pub fn en_consola() -> bool {
    CONSOLA.load(Ordering::Relaxed)
}

/// Carpeta `registro` junto al .exe.
pub fn carpeta() -> &'static Path {
    static CARPETA: OnceLock<PathBuf> = OnceLock::new();
    CARPETA.get_or_init(|| {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|p| p.join("registro")))
            .unwrap_or_else(|| PathBuf::from("registro"))
    })
}

/// Crea la carpeta solo para SYSTEM y administradores (los usuarios pueden leer).
pub fn preparar_carpeta() -> std::io::Result<()> {
    seguridad::crear_carpeta_protegida(carpeta(), false, false)
}

pub fn escribir(mensaje: &str) {
    let linea = format!("{}  {mensaje}\r\n", sistema::hora_local());
    {
        let _cerrojo = CERROJO.lock().unwrap_or_else(|e| e.into_inner());
        let archivo = carpeta().join("servicio.log");
        // Que no crezca sin límite: a partir de 1 MB se empieza de nuevo (se guarda el anterior).
        if fs::metadata(&archivo).is_ok_and(|m| m.len() > 1_000_000) {
            let _ = fs::rename(&archivo, carpeta().join("servicio.log.1"));
        }
        // Sin permisos (pruebas con --consola sin administrador) solo se muestra en pantalla.
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&archivo) {
            let _ = f.write_all(linea.as_bytes());
        }
    }

    if en_consola() {
        print!("{linea}");
    }
}
