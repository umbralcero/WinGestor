//! Lectura del registro de Windows (solo lectura: el motor nunca escribe en él).

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
    REG_DWORD, REG_EXPAND_SZ, REG_SZ, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW,
};

use crate::util::{ancho, de_ancho};

/// Qué vista del registro abrir (los programas de 32 bits se registran aparte en Windows de 64 bits).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Vista {
    Predeterminada,
    Bits64,
    Bits32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Raiz {
    Equipo,
    Usuario,
}

/// Una clave abierta para leer.
pub struct Clave(HKEY);

impl Clave {
    pub fn abrir(raiz: Raiz, ruta: &str, vista: Vista) -> Option<Self> {
        let raiz = match raiz {
            Raiz::Equipo => HKEY_LOCAL_MACHINE,
            Raiz::Usuario => HKEY_CURRENT_USER,
        };
        Self::abrir_en(raiz, ruta, vista)
    }

    pub fn subclave(&self, nombre: &str) -> Option<Self> {
        Self::abrir_en(self.0, nombre, Vista::Predeterminada)
    }

    fn abrir_en(padre: HKEY, ruta: &str, vista: Vista) -> Option<Self> {
        let acceso = KEY_READ
            | match vista {
                Vista::Predeterminada => 0,
                Vista::Bits64 => KEY_WOW64_64KEY,
                Vista::Bits32 => KEY_WOW64_32KEY,
            };
        let mut clave = null_mut();
        // SAFETY: ruta terminada en cero; `clave` la rellena Windows y se cierra en Drop.
        let resultado =
            unsafe { RegOpenKeyExW(padre, ancho(ruta).as_ptr(), 0, acceso, &mut clave) };
        (resultado == ERROR_SUCCESS).then_some(Self(clave))
    }

    /// Nombres de las subclaves.
    pub fn subclaves(&self) -> Vec<String> {
        let mut nombres = Vec::new();
        let mut buffer = [0u16; 256];
        for indice in 0.. {
            let mut largo = buffer.len() as u32;
            // SAFETY: búfer propio con su tamaño; los demás parámetros opcionales van a null.
            let resultado = unsafe {
                RegEnumKeyExW(
                    self.0,
                    indice,
                    buffer.as_mut_ptr(),
                    &mut largo,
                    null(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            if resultado != ERROR_SUCCESS {
                break;
            }
            nombres.push(String::from_utf16_lossy(&buffer[..largo as usize]));
        }
        nombres
    }

    fn valor(&self, nombre: &str) -> Option<(u32, Vec<u8>)> {
        let nombre = ancho(nombre);
        let mut tipo = 0u32;
        let mut largo = 0u32;
        // SAFETY: primero se pregunta el tamaño; después se lee en un búfer de ese tamaño.
        unsafe {
            if RegQueryValueExW(
                self.0,
                nombre.as_ptr(),
                null(),
                &mut tipo,
                null_mut(),
                &mut largo,
            ) != ERROR_SUCCESS
            {
                return None;
            }
            let mut datos = vec![0u8; largo as usize + 2];
            let mut largo = datos.len() as u32;
            if RegQueryValueExW(
                self.0,
                nombre.as_ptr(),
                null(),
                &mut tipo,
                datos.as_mut_ptr(),
                &mut largo,
            ) != ERROR_SUCCESS
            {
                return None;
            }
            datos.truncate(largo as usize);
            Some((tipo, datos))
        }
    }

    /// Valor de texto (REG_SZ o REG_EXPAND_SZ, sin expandir las variables), o None.
    pub fn texto(&self, nombre: &str) -> Option<String> {
        let (tipo, datos) = self.valor(nombre)?;
        if tipo != REG_SZ && tipo != REG_EXPAND_SZ {
            return None;
        }
        let unidades: Vec<u16> = datos
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        Some(de_ancho(&unidades))
    }

    /// Valor numérico (REG_DWORD), o None.
    pub fn numero(&self, nombre: &str) -> Option<u32> {
        let (tipo, datos) = self.valor(nombre)?;
        (tipo == REG_DWORD && datos.len() >= 4)
            .then(|| u32::from_le_bytes([datos[0], datos[1], datos[2], datos[3]]))
    }

    /// True si el valor existe (de cualquier tipo).
    pub fn tiene(&self, nombre: &str) -> bool {
        self.valor(nombre).is_some()
    }
}

impl Drop for Clave {
    fn drop(&mut self) {
        // SAFETY: la abrió RegOpenKeyExW.
        unsafe { RegCloseKey(self.0) };
    }
}

/// Expande las variables de entorno de Windows ("%ProgramFiles%\…").
pub fn expandir(texto: &str) -> String {
    if !texto.contains('%') {
        return texto.to_owned();
    }
    let origen = ancho(texto);
    // SAFETY: primero se pregunta el tamaño necesario; después se expande en un búfer de ese tamaño.
    unsafe {
        let largo = ExpandEnvironmentStringsW(origen.as_ptr(), null_mut(), 0);
        if largo == 0 {
            return texto.to_owned();
        }
        let mut destino = vec![0u16; largo as usize];
        if ExpandEnvironmentStringsW(origen.as_ptr(), destino.as_mut_ptr(), largo) == 0 {
            return texto.to_owned();
        }
        de_ancho(&destino)
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn lee_el_registro() {
        let clave = Clave::abrir(
            Raiz::Equipo,
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
            Vista::Bits64,
        )
        .unwrap();
        assert!(
            clave
                .texto("ProductName")
                .is_some_and(|n| n.contains("Windows"))
        );
        assert!(clave.numero("CurrentMajorVersionNumber").is_some());
        assert!(clave.texto("NoExiste").is_none());
    }

    #[test]
    fn expande_variables() {
        assert!(!expandir("%SystemRoot%\\System32").contains('%'));
        assert_eq!(expandir("sin variables"), "sin variables");
    }
}
