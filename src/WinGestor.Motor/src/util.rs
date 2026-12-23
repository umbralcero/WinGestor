//! Utilidades: texto de Windows, horas, carpetas y archivos temporales.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

/// Versión de WinGestor (la del archivo VERSION, grabada por build.rs).
pub const VERSION: &str = env!("WINGESTOR_VERSION");

/// Texto de Windows (UTF-16 terminado en cero).
pub fn ancho(texto: impl AsRef<OsStr>) -> Vec<u16> {
    texto.as_ref().encode_wide().chain(Some(0)).collect()
}

/// Texto de un búfer UTF-16 de Windows (hasta el primer cero).
pub fn de_ancho(texto: &[u16]) -> String {
    let fin = texto.iter().position(|&c| c == 0).unwrap_or(texto.len());
    String::from_utf16_lossy(&texto[..fin])
}

/// Segundos desde 1970 (UTC).
pub fn ahora() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Hora local de un instante en segundos desde 1970.
fn local(segundos: i64) -> Option<SYSTEMTIME> {
    let intervalos = (segundos as u64)
        .checked_mul(10_000_000)?
        .checked_add(116_444_736_000_000_000)?;
    let tiempo = FILETIME {
        dwLowDateTime: intervalos as u32,
        dwHighDateTime: (intervalos >> 32) as u32,
    };
    // SAFETY: estructuras propias; Windows solo las rellena.
    unsafe {
        let mut utc = std::mem::zeroed();
        let mut hora = std::mem::zeroed();
        (FileTimeToSystemTime(&tiempo, &mut utc) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut hora) != 0)
            .then_some(hora)
    }
}

/// Diferencia de la hora local con UTC en ese instante, en segundos (+3600 en invierno en España).
fn desfase(segundos: i64) -> i64 {
    let Some(h) = local(segundos) else { return 0 };
    dias_desde_1970(h.wYear as i64, h.wMonth as i64, h.wDay as i64) * 86400
        + h.wHour as i64 * 3600
        + h.wMinute as i64 * 60
        + h.wSecond as i64
        - segundos
}

/// Días desde el 1-1-1970 de una fecha del calendario gregoriano.
fn dias_desde_1970(ano: i64, mes: i64, dia: i64) -> i64 {
    let (a, m) = if mes <= 2 {
        (ano - 1, mes + 9)
    } else {
        (ano, mes - 3)
    };
    let era = a.div_euclid(400);
    let ano_era = a - era * 400;
    let dia_ano = (153 * m + 2) / 5 + dia - 1;
    let dia_era = ano_era * 365 + ano_era / 4 - ano_era / 100 + dia_ano;
    era * 146_097 + dia_era - 719_468
}

/// Fecha y hora local con su desfase ("2026-12-20T22:15:03+01:00").
pub fn iso_local(segundos: i64) -> String {
    let Some(h) = local(segundos) else {
        return String::new();
    };
    let d = desfase(segundos);
    let signo = if d < 0 { '-' } else { '+' };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{signo}{:02}:{:02}",
        h.wYear,
        h.wMonth,
        h.wDay,
        h.wHour,
        h.wMinute,
        h.wSecond,
        d.abs() / 3600,
        d.abs() % 3600 / 60
    )
}

/// Lee una fecha ISO 8601 ("2026-12-20T22:15:03.1234567+01:00", con "Z" o sin zona = hora local) y devuelve los
/// segundos desde 1970.
pub fn leer_iso(texto: &str) -> Option<i64> {
    let t = texto.trim();
    let numero = |desde: usize, largo: usize| t.get(desde..desde + largo)?.parse::<i64>().ok();
    let (ano, mes, dia) = (numero(0, 4)?, numero(5, 2)?, numero(8, 2)?);
    let (hora, minuto, segundo) = (numero(11, 2)?, numero(14, 2)?, numero(17, 2)?);
    let base = dias_desde_1970(ano, mes, dia) * 86400 + hora * 3600 + minuto * 60 + segundo;
    let resto = t
        .get(19..)?
        .trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    Some(match resto.chars().next() {
        Some('Z') => base,
        Some(signo @ ('+' | '-')) => {
            let h: i64 = resto.get(1..3)?.parse().ok()?;
            let m: i64 = resto.get(4..6)?.parse().ok()?;
            let d = h * 3600 + m * 60;
            if signo == '+' { base - d } else { base + d }
        }
        _ => base - desfase(base),
    })
}

/// Las 00:00 de hoy (hora local), en segundos desde 1970.
pub fn inicio_del_dia() -> i64 {
    let ahora = ahora();
    let local = ahora + desfase(ahora);
    local - local.rem_euclid(86400) - desfase(ahora)
}

/// Número con separador de miles a la española ("12.345").
pub fn miles(n: i64) -> String {
    let cifras = n.unsigned_abs().to_string();
    let mut texto = String::new();
    for (i, c) in cifras.chars().enumerate() {
        if i > 0 && (cifras.len() - i).is_multiple_of(3) {
            texto.push(if crate::idioma::ingles() { ',' } else { '.' });
        }
        texto.push(c);
    }
    if n < 0 { format!("-{texto}") } else { texto }
}

/// "15:42" en la hora local.
pub fn hora_minuto(segundos: i64) -> String {
    local(segundos).map_or_else(
        || "?".to_owned(),
        |h| format!("{:02}:{:02}", h.wHour, h.wMinute),
    )
}

/// "2026-12-20 15:42:41" en la hora local (el formato de agente.log).
pub fn fecha_hora(segundos: i64) -> String {
    local(segundos).map_or_else(String::new, |h| {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            h.wYear, h.wMonth, h.wDay, h.wHour, h.wMinute, h.wSecond
        )
    })
}

/// `%LOCALAPPDATA%\WinGestor`: configuración, estado y registro (los mismos que usan el icono y WinGestor.exe).
pub fn carpeta_datos() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map_or_else(|| PathBuf::from("."), PathBuf::from)
        .join("WinGestor")
}

/// Carpeta de este .exe (la de la instalación, con WinGestor.exe y el icono).
pub fn carpeta_programa() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Variable de entorno como ruta, si existe.
pub fn variable(nombre: &str) -> Option<PathBuf> {
    std::env::var_os(nombre)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Nombre aleatorio para archivos temporales (128 bits del generador del sistema).
pub fn aleatorio() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    // RandomState se siembra con el generador aleatorio del sistema operativo.
    let mut a = RandomState::new().build_hasher();
    a.write_u64(ahora() as u64);
    let mut b = RandomState::new().build_hasher();
    b.write_u32(std::process::id());
    format!("{:016x}{:016x}", a.finish(), b.finish())
}

/// Hash SHA-256 en hexadecimal (mayúsculas).
pub fn sha256(texto: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(texto.as_bytes())
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect()
}

/// Normaliza nombres de paquetes de Python como pip (PEP 503): "huggingface_hub" == "huggingface-hub".
pub fn canonico(nombre: &str) -> String {
    let mut salida = String::with_capacity(nombre.len());
    let mut separador = false;
    for c in nombre.chars() {
        if matches!(c, '-' | '_' | '.') {
            separador = true;
            continue;
        }
        if separador {
            salida.push('-');
        }
        separador = false;
        salida.extend(c.to_lowercase());
    }
    if separador {
        salida.push('-');
    }
    salida
}

/// Compara sin distinguir mayúsculas (como StringComparer.OrdinalIgnoreCase para nombres y rutas).
pub fn igual(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

/// Posición de `patron` (ASCII) en `texto` sin distinguir mayúsculas; siempre en un límite de carácter.
pub fn buscar(texto: &str, patron: &str) -> Option<usize> {
    let (t, p) = (texto.as_bytes(), patron.as_bytes());
    texto
        .char_indices()
        .map(|(i, _)| i)
        .find(|&i| t.len() >= i + p.len() && t[i..i + p.len()].eq_ignore_ascii_case(p))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn nombres_canonicos() {
        assert_eq!(canonico("huggingface_hub"), "huggingface-hub");
        assert_eq!(canonico("Zope.Interface"), "zope-interface");
        assert_eq!(canonico("a__b--c"), "a-b-c");
    }

    #[test]
    fn buscar_sin_mayusculas() {
        assert_eq!(buscar(r"C:\Ñu\APP.EXE /S", ".exe"), Some(10));
        assert_eq!(buscar("nada", ".exe"), None);
    }

    #[test]
    fn fechas_iso() {
        assert_eq!(leer_iso("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            leer_iso("2026-12-20T22:15:03.1234567+01:00"),
            Some(1_797_801_303)
        );
        let ahora = ahora();
        assert_eq!(leer_iso(&iso_local(ahora)), Some(ahora));
        assert!(leer_iso("no es fecha").is_none());
    }

    #[test]
    fn hash_en_mayusculas() {
        assert_eq!(&sha256("abc")[..8], "BA7816BF");
    }

    #[test]
    fn aleatorios_distintos() {
        assert_ne!(aleatorio(), aleatorio());
        assert_eq!(aleatorio().len(), 32);
    }
}
