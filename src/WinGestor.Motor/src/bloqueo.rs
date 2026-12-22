//! Impide que la ventana y la comprobación actualicen a la vez (dos pip install en el mismo entorno lo dejarían
//! roto). Es un semáforo con nombre, compartido por la sesión.

use std::ptr::null;
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CreateSemaphoreW, ReleaseSemaphore, WaitForSingleObject,
};

use crate::util::ancho;

const NOMBRE: &str = r"Local\WinGestor.Actualizaciones";

pub struct Bloqueo(HANDLE);

// SAFETY: un semáforo de Windows se puede soltar desde cualquier hilo (no es como un mutex).
unsafe impl Send for Bloqueo {}

impl Bloqueo {
    /// Intenta tomarlo sin esperar. None si otro proceso está actualizando.
    pub fn intentar() -> Option<Self> {
        // SAFETY: nombre terminado en cero; el handle se cierra al soltar el bloqueo o aquí.
        unsafe {
            let semaforo = CreateSemaphoreW(null(), 1, 1, ancho(NOMBRE).as_ptr());
            if semaforo.is_null() {
                return None;
            }
            if WaitForSingleObject(semaforo, 0) == WAIT_OBJECT_0 {
                return Some(Self(semaforo));
            }
            CloseHandle(semaforo);
            None
        }
    }

    /// Espera hasta tomarlo.
    pub fn esperar() -> Self {
        loop {
            if let Some(b) = Self::intentar() {
                return b;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    }
}

impl Drop for Bloqueo {
    fn drop(&mut self) {
        // SAFETY: se tomó con WaitForSingleObject; se suelta y se cierra una vez.
        unsafe {
            ReleaseSemaphore(self.0, 1, std::ptr::null_mut());
            CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn solo_uno_a_la_vez() {
        let primero = Bloqueo::intentar().expect("libre");
        assert!(Bloqueo::intentar().is_none());
        drop(primero);
        assert!(Bloqueo::intentar().is_some());
    }
}
