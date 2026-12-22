//! Lo que se limpia al arrancar el servicio.

use std::os::windows::fs::MetadataExt;

use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

use crate::seguridad;

/// Prefijo de las carpetas de descarga de la autoactualización.
pub const PREFIJO_DESCARGAS: &str = "WinGestor-servicio-";

/// Carpetas de autoactualización que quedaron a medias (el MSI reinicia el servicio antes de que las borre).
/// Solo las que creó SYSTEM: nunca se borra algo que haya podido preparar otro usuario.
pub fn ejecutar() {
    let Ok(entradas) = std::fs::read_dir(std::env::temp_dir()) else { return };
    for entrada in entradas.flatten() {
        if !entrada.file_name().to_string_lossy().starts_with(PREFIJO_DESCARGAS) {
            continue;
        }
        let ruta = entrada.path();
        // Sin seguir enlaces: un enlace o una unión nunca se recorre ni se borra lo que hay detrás.
        let Ok(datos) = std::fs::symlink_metadata(&ruta) else { continue };
        if !datos.is_dir() || datos.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            continue;
        }
        if seguridad::es_de_system(&ruta) {
            let _ = std::fs::remove_dir_all(&ruta);
        }
    }
}
