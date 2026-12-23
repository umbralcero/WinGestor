//! El idioma de los textos: español o inglés. Lo comparten los cuatro programas.
//!
//! Cada texto lleva sus dos versiones juntas: `t!("Cerrar", "Close")` para los fijos y
//! `tf!("Faltan {n}", "{n} missing")` para los que llevan datos.
//!
//! Lo que se guarda, se compara o viaja entre programas (claves, veredictos, órdenes) no se traduce.

use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;

/// Campo de `settings.json`: "es", "en" o, si no está, el de Windows.
#[allow(dead_code)]
pub const AJUSTE: &str = "Language";

static INGLES: AtomicBool = AtomicBool::new(false);

/// Fija el idioma: el elegido o, si no se ha elegido ninguno, el de Windows.
pub fn fijar(elegido: Option<&str>) {
    let ingles = match elegido {
        Some("es") => false,
        Some("en") => true,
        // SAFETY: no recibe nada.
        _ => !habla_espanol(unsafe { GetUserDefaultUILanguage() }),
    };
    INGLES.store(ingles, Ordering::Relaxed);
}

/// Windows en español, catalán, euskera o gallego.
fn habla_espanol(idioma: u16) -> bool {
    matches!(idioma & 0x3ff, 0x0a | 0x03 | 0x2d | 0x56)
}

pub fn ingles() -> bool {
    #[cfg(test)]
    if EN_PRUEBAS.get() {
        return true;
    }
    INGLES.load(Ordering::Relaxed)
}

/// Un número ya escrito con punto, con el signo decimal del idioma.
#[allow(dead_code)]
pub fn decimales(numero: String) -> String {
    if ingles() {
        numero
    } else {
        numero.replace('.', ",")
    }
}

macro_rules! t {
    ($es:expr, $en:expr $(,)?) => {
        if $crate::idioma::ingles() { $en } else { $es }
    };
}

macro_rules! tf {
    ($es:literal, $en:literal $(, $($resto:tt)*)?) => {
        if $crate::idioma::ingles() {
            format!($en $(, $($resto)*)?)
        } else {
            format!($es $(, $($resto)*)?)
        }
    };
}

#[cfg(test)]
thread_local! {
    static EN_PRUEBAS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Hace algo en inglés, solo en el hilo de esta prueba.
#[cfg(test)]
#[allow(dead_code)]
pub fn en_ingles<R>(f: impl FnOnce() -> R) -> R {
    EN_PRUEBAS.set(true);
    let r = f();
    EN_PRUEBAS.set(false);
    r
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn idiomas_de_windows() {
        for id in [0x0c0a, 0x080a, 0x0403, 0x042d, 0x0456] {
            assert!(habla_espanol(id), "{id:04x}");
        }
        for id in [0x0409, 0x0809, 0x040c, 0x0407, 0x0416] {
            assert!(!habla_espanol(id), "{id:04x}");
        }
    }

    #[test]
    fn textos_en_los_dos_idiomas() {
        let n = 2;
        assert_eq!(t!("Cerrar", "Close"), "Cerrar");
        assert_eq!(
            tf!("Faltan {n} de {}", "{n} of {} missing", 3),
            "Faltan 2 de 3"
        );
        assert_eq!(decimales("1.5".into()), "1,5");
        en_ingles(|| {
            assert_eq!(t!("Cerrar", "Close"), "Close");
            assert_eq!(
                tf!("Faltan {n} de {}", "{n} of {} missing", 3),
                "2 of 3 missing"
            );
            assert_eq!(decimales("1.5".into()), "1.5");
        });
    }
}
