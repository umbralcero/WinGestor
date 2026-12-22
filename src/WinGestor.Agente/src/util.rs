//! Utilidades: texto de Windows, horas y carpetas.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

/// Texto de Windows (UTF-16 terminado en cero).
pub fn ancho(texto: impl AsRef<OsStr>) -> Vec<u16> {
    texto.as_ref().encode_wide().chain(Some(0)).collect()
}

/// Copia `texto` en un campo de tamaño fijo de Windows, cortándolo con "…" si no cabe.
pub fn copiar_en(destino: &mut [u16], texto: &str) {
    let mut unidades: Vec<u16> = texto.encode_utf16().collect();
    if unidades.len() >= destino.len() {
        unidades.truncate(destino.len() - 2);
        // No dejar medio carácter (pares sustitutos de UTF-16).
        if unidades.last().is_some_and(|u| (0xD800..0xDC00).contains(u)) {
            unidades.pop();
        }
        unidades.push('…' as u16);
    }
    destino[..unidades.len()].copy_from_slice(&unidades);
    destino[unidades.len()] = 0;
}

/// Segundos desde 1970 (UTC).
pub fn ahora() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Hora local de un instante en segundos desde 1970.
fn local(segundos: i64) -> Option<SYSTEMTIME> {
    let intervalos = (segundos as u64).checked_mul(10_000_000)?.checked_add(116_444_736_000_000_000)?;
    let tiempo = FILETIME { dwLowDateTime: intervalos as u32, dwHighDateTime: (intervalos >> 32) as u32 };
    // SAFETY: estructuras propias; Windows solo las rellena.
    unsafe {
        let mut utc = std::mem::zeroed();
        let mut hora = std::mem::zeroed();
        (FileTimeToSystemTime(&tiempo, &mut utc) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut hora) != 0)
            .then_some(hora)
    }
}

/// "15:42" en la hora local.
pub fn hora_minuto(segundos: i64) -> String {
    local(segundos).map_or_else(|| "?".to_owned(), |h| format!("{:02}:{:02}", h.wHour, h.wMinute))
}

/// "2026-12-20 15:42:41" en la hora local (el formato de agente.log).
pub fn fecha_hora(segundos: i64) -> String {
    local(segundos).map_or_else(String::new, |h| {
        format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", h.wYear, h.wMonth, h.wDay, h.wHour, h.wMinute, h.wSecond)
    })
}

/// `%LOCALAPPDATA%\WinGestor`: configuración, estado y registro (los mismos que usa WinGestor.exe).
pub fn carpeta_datos() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map_or_else(|| PathBuf::from("."), PathBuf::from).join("WinGestor")
}

/// Carpeta de este .exe (la de la instalación, con WinGestor.exe).
pub fn carpeta_programa() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn copiar_corta_con_puntos() {
        let mut campo = [0u16; 8];
        copiar_en(&mut campo, "hola");
        assert_eq!(String::from_utf16_lossy(&campo[..4]), "hola");
        assert_eq!(campo[4], 0);
        copiar_en(&mut campo, "demasiado largo");
        let fin = campo.iter().position(|&c| c == 0).unwrap();
        assert_eq!(String::from_utf16_lossy(&campo[..fin]), "demasi…");
    }
}
