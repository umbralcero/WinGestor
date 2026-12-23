//! Tuberías con nombre de Windows en modo superpuesto (se puede leer en un hilo y escribir en otro a la vez). Las usan
//! el canal con el icono (`canal.rs`), la sesión con la ventana (`ventana.rs`) y el ayudante con permisos
//! (`ayudante.rs`).

use std::io;
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, GetLastError,
    HANDLE, INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
    PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, GetNamedPipeServerProcessId,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW, WaitForMultipleObjects,
};

use crate::util::{self, ancho};

/// Una línea más larga se considera un error del otro lado (la lista de paquetes cabe de sobra).
pub const MAX_LINEA: usize = 16 * 1024 * 1024;

pub struct Tuberia(HANDLE);

// SAFETY: un handle de tubería abierto en modo superpuesto se puede usar desde varios hilos a la vez.
unsafe impl Send for Tuberia {}
unsafe impl Sync for Tuberia {}

impl Drop for Tuberia {
    fn drop(&mut self) {
        // SAFETY: handle propio que nadie más cierra.
        unsafe { CloseHandle(self.0) };
    }
}

impl Tuberia {
    /// Se conecta como cliente (`\\.\pipe\…`), esperando hasta `espera_ms` a que esté libre. Solo identificación: el
    /// servidor no puede hacerse pasar por este proceso.
    pub fn abrir(nombre: &str, espera_ms: u32) -> Option<Tuberia> {
        let nombre = ancho(nombre);
        // SAFETY: nombre terminado en cero; el handle pasa a una Tuberia que lo cierra.
        unsafe {
            WaitNamedPipeW(nombre.as_ptr(), espera_ms);
            let h = CreateFileW(
                nombre.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                null_mut(),
            );
            (h != INVALID_HANDLE_VALUE).then_some(Tuberia(h))
        }
    }

    /// Crea el servidor de una tubería nueva (falla si ya existe: nadie puede adelantarse y crearla antes) con los
    /// permisos de `sddl`, solo local y para un único cliente.
    pub fn crear(nombre: &str, sddl: &str) -> io::Result<Tuberia> {
        let nombre = ancho(nombre);
        let sddl = ancho(sddl);
        // SAFETY: cadenas terminadas en cero; el descriptor se libera con LocalFree; el handle pasa a una Tuberia.
        unsafe {
            let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let atributos = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            let h = CreateNamedPipeW(
                nombre.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                64 * 1024,
                64 * 1024,
                0,
                &atributos,
            );
            let error = io::Error::last_os_error();
            LocalFree(descriptor);
            if h == INVALID_HANDLE_VALUE {
                return Err(error);
            }
            Ok(Tuberia(h))
        }
    }

    /// Espera a que se conecte un cliente, o a que termine el proceso `vigilar` (None: sin límite). True si se ha
    /// conectado.
    pub fn esperar_cliente(&self, vigilar: Option<HANDLE>) -> bool {
        // SAFETY: el evento y la estructura OVERLAPPED viven hasta que la operación termina o se cancela aquí.
        unsafe {
            let evento = CreateEventW(null(), 1, 0, null());
            if evento.is_null() {
                return false;
            }
            let mut superpuesta: OVERLAPPED = std::mem::zeroed();
            superpuesta.hEvent = evento;
            let conectado = if ConnectNamedPipe(self.0, &mut superpuesta) != 0 {
                true
            } else {
                match GetLastError() {
                    ERROR_PIPE_CONNECTED => true,
                    ERROR_IO_PENDING => {
                        let mut esperas = vec![evento];
                        esperas.extend(vigilar);
                        let r = WaitForMultipleObjects(
                            esperas.len() as u32,
                            esperas.as_ptr(),
                            0,
                            INFINITE,
                        );
                        if r == WAIT_OBJECT_0 {
                            let mut bytes = 0;
                            GetOverlappedResult(self.0, &superpuesta, &mut bytes, 1) != 0
                        } else {
                            CancelIoEx(self.0, &superpuesta);
                            let mut bytes = 0;
                            GetOverlappedResult(self.0, &superpuesta, &mut bytes, 1);
                            false
                        }
                    }
                    _ => false,
                }
            };
            CloseHandle(evento);
            conectado
        }
    }

    /// Una operación de E/S superpuesta, esperando a que termine. Devuelve los bytes transferidos.
    fn operar(&self, operacion: impl FnOnce(HANDLE, *mut OVERLAPPED) -> i32) -> io::Result<u32> {
        // SAFETY: el evento y la estructura OVERLAPPED viven hasta que la operación termina (se espera aquí).
        unsafe {
            let evento = CreateEventW(null(), 1, 0, null());
            if evento.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mut superpuesta: OVERLAPPED = std::mem::zeroed();
            superpuesta.hEvent = evento;
            let mut bytes = 0;
            let resultado =
                if operacion(self.0, &mut superpuesta) != 0 || GetLastError() == ERROR_IO_PENDING {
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

    pub fn leer(&self, buffer: &mut [u8]) -> io::Result<u32> {
        // SAFETY: el buffer vive hasta que la operación termina.
        self.operar(|h, o| unsafe {
            ReadFile(h, buffer.as_mut_ptr(), buffer.len() as u32, null_mut(), o)
        })
    }

    pub fn escribir(&self, datos: &[u8]) -> io::Result<()> {
        let mut resto = datos;
        while !resto.is_empty() {
            // SAFETY: los datos viven hasta que la operación termina.
            let n = self.operar(|h, o| unsafe {
                WriteFile(h, resto.as_ptr(), resto.len() as u32, null_mut(), o)
            })?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            resto = &resto[n as usize..];
        }
        Ok(())
    }

    /// Escribe un JSON en una línea.
    pub fn enviar(&self, valor: &serde_json::Value) -> io::Result<()> {
        let mut texto = valor.to_string();
        texto.push('\n');
        self.escribir(texto.as_bytes())
    }

    /// Lee líneas hasta que se cierra la conexión (o llega una demasiado larga) y llama a `cada` con cada una.
    pub fn leer_lineas(&self, mut cada: impl FnMut(&str)) {
        let mut pendiente: Vec<u8> = Vec::new();
        let mut buffer = vec![0u8; 64 * 1024];
        while let Ok(n) = self.leer(&mut buffer) {
            if n == 0 {
                break;
            }
            pendiente.extend_from_slice(&buffer[..n as usize]);
            while let Some(fin) = pendiente.iter().position(|b| *b == b'\n') {
                let linea: Vec<u8> = pendiente.drain(..=fin).collect();
                let texto = String::from_utf8_lossy(&linea);
                let texto = texto.trim();
                if !texto.is_empty() {
                    cada(texto);
                }
            }
            if pendiente.len() > MAX_LINEA {
                break;
            }
        }
    }

    pub fn pid_servidor(&self) -> Option<u32> {
        let mut pid = 0;
        // SAFETY: handle de la tubería válido.
        (unsafe { GetNamedPipeServerProcessId(self.0, &mut pid) } != 0).then_some(pid)
    }

    pub fn pid_cliente(&self) -> Option<u32> {
        let mut pid = 0;
        // SAFETY: handle de la tubería válido.
        (unsafe { GetNamedPipeClientProcessId(self.0, &mut pid) } != 0).then_some(pid)
    }

    /// ¿Atiende la tubería el ejecutable `exe` de la carpeta de este programa?
    pub fn servidor_es(&self, exe: &str) -> bool {
        let Some(ruta) = self.pid_servidor().and_then(ruta_de_proceso) else {
            return false;
        };
        let esperada = util::carpeta_programa().join(exe);
        util::igual(&ruta, &esperada.to_string_lossy()) || Path::new(&ruta) == esperada
    }
}

/// Ruta completa del ejecutable de un proceso.
pub fn ruta_de_proceso(pid: u32) -> Option<String> {
    // SAFETY: OpenProcess de consulta; el handle se cierra aquí.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buffer = [0u16; 1024];
        let mut largo = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buffer.as_mut_ptr(), &mut largo) != 0;
        CloseHandle(h);
        ok.then(|| String::from_utf16_lossy(&buffer[..largo as usize]))
    }
}
