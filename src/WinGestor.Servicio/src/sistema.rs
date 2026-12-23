//! Pequeñas utilidades de Windows: rutas del sistema, hora local, usuario y números aleatorios.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetSystemDirectoryW};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::System::WindowsProgramming::GetUserNameW;

/// Texto de Windows (UTF-16 terminado en cero).
pub fn ancho(texto: impl AsRef<OsStr>) -> Vec<u16> {
    texto.as_ref().encode_wide().chain(Some(0)).collect()
}

/// Cadena UTF-16 terminada en cero → String.
///
/// # Safety
/// `puntero` debe apuntar a una cadena UTF-16 válida terminada en cero.
pub unsafe fn desde_ancho(puntero: *const u16) -> String {
    let mut largo = 0;
    // SAFETY: lo garantiza quien llama.
    unsafe {
        while *puntero.add(largo) != 0 {
            largo += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(puntero, largo))
    }
}

/// Un programa de `C:\Windows\System32` por su ruta completa (nunca se busca en el PATH).
pub fn programa_del_sistema(relativo: &str) -> PathBuf {
    let mut buffer = [0u16; 260];
    // SAFETY: el buffer es válido y se pasa su tamaño.
    let largo = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    let carpeta = if largo > 0 && largo < buffer.len() {
        PathBuf::from(String::from_utf16_lossy(&buffer[..largo]))
    } else {
        PathBuf::from(r"C:\Windows\System32")
    };
    carpeta.join(relativo)
}

/// Un número de `HKLM\SOFTWARE\WinGestor\Servicio` (solo lo puede cambiar un administrador).
pub fn ajuste(nombre: &str) -> Option<u32> {
    let (clave, nombre) = (ancho(r"SOFTWARE\WinGestor\Servicio"), ancho(nombre));
    let mut valor = 0u32;
    let mut bytes = size_of::<u32>() as u32;
    // SAFETY: cadenas terminadas en cero; el destino es un u32 propio y se pasa su tamaño.
    let codigo = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            clave.as_ptr(),
            nombre.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&raw mut valor).cast(),
            &mut bytes,
        )
    };
    (codigo == 0).then_some(valor)
}

/// "2026-12-19 18:54:27" en la hora local del equipo.
pub fn hora_local() -> String {
    // SAFETY: GetLocalTime solo rellena la estructura.
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

/// Nombre de la cuenta con la que se ejecuta el servicio ("SYSTEM").
pub fn usuario_actual() -> String {
    let mut buffer = [0u16; 257];
    let mut largo = buffer.len() as u32;
    // SAFETY: el buffer es válido y se pasa su tamaño.
    if unsafe { GetUserNameW(buffer.as_mut_ptr(), &mut largo) } != 0 && largo > 0 {
        String::from_utf16_lossy(&buffer[..largo as usize - 1])
    } else {
        t!("desconocido", "unknown").to_owned()
    }
}

/// SID de la cuenta del proceso, como texto ("S-1-5-18" para SYSTEM).
pub fn sid_actual() -> std::io::Result<String> {
    // SAFETY: llamadas a la API de Windows con buffers propios; el token y la cadena se liberan siempre.
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut buffer = vec![0u64; 64]; // 512 bytes, alineados para TOKEN_USER.
        let mut largo = 0u32;
        let bien = GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            (buffer.len() * 8) as u32,
            &mut largo,
        );
        let error = std::io::Error::last_os_error();
        CloseHandle(token);
        if bien == 0 {
            return Err(error);
        }

        let usuario = &*(buffer.as_ptr() as *const TOKEN_USER);
        let mut texto = null_mut();
        if ConvertSidToStringSidW(usuario.User.Sid, &mut texto) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let sid = desde_ancho(texto);
        LocalFree(texto.cast());
        Ok(sid)
    }
}

/// 16 bytes aleatorios del generador del sistema, en hexadecimal (para nombres de carpeta imprevisibles).
pub fn aleatorio_hex() -> std::io::Result<String> {
    let mut bytes = [0u8; 16];
    // SAFETY: el buffer es válido y se pasa su tamaño.
    let estado = unsafe {
        BCryptGenRandom(null_mut(), bytes.as_mut_ptr(), bytes.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG)
    };
    if estado != 0 {
        return Err(std::io::Error::other(format!("BCryptGenRandom: 0x{estado:08X}")));
    }
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
