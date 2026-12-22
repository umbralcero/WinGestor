//! `WinGestor.Motor.exe --instalar-servicio`: la opción del menú del icono que instala el servicio de Windows con el MSI
//! que viene junto a este .exe. Es el único aviso de UAC (msiexec, firmado por Microsoft, para todo el equipo).

use std::fs::OpenOptions;
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;

use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::ERROR_CANCELLED;
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

use crate::ayudante::elevado;
use crate::{canal, registro, util};

/// La huella del MSI, grabada al compilar (compilar.ps1 y publicar.yml).
const HUELLA: Option<&str> = option_env!("WINGESTOR_SERVICIO_SHA256");

pub fn ejecutar() -> i32 {
    match instalar() {
        Ok(()) => {
            canal::avisar(
                "Servicio de WinGestor instalado",
                "Los programas de todo el equipo se actualizarán solos, sin avisos de UAC.",
                false,
            );
            0
        }
        Err(e) => {
            registro::escribir(&format!("No se ha instalado el servicio: {e}"));
            canal::avisar("No se ha instalado el servicio", &e, true);
            1
        }
    }
}

fn huella_de(datos: &[u8]) -> String {
    Sha256::digest(datos)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect()
}

fn instalar() -> Result<(), String> {
    let msi = util::carpeta_programa().join("WinGestor.Servicio.msi");
    if !msi.is_file() {
        return Err("no se encuentra el instalador del servicio junto a WinGestor".into());
    }
    let esperada = HUELLA.filter(|h| h.len() == 64).ok_or(
        "este WinGestor no lleva la huella del instalador del servicio (compilación de desarrollo)",
    )?;

    // El MSI está en la carpeta del usuario, que cualquier programa suyo puede modificar, y el aviso de UAC solo dice
    // "Instalador de Windows". Por eso: se abre impidiendo que nadie lo cambie o lo sustituya, se comprueba su huella
    // con la grabada en este .exe y se mantiene abierto mientras se instala.
    let mut abierto = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&msi)
        .map_err(|e| format!("no se pudo abrir el instalador del servicio: {e}"))?;
    let mut datos = Vec::new();
    abierto
        .read_to_end(&mut datos)
        .map_err(|e| format!("no se pudo leer el instalador del servicio: {e}"))?;
    let huella = huella_de(&datos);
    drop(datos);
    if !huella.eq_ignore_ascii_case(esperada) {
        registro::escribir(&format!(
            "Instalación del servicio rechazada: la huella del MSI no coincide ({huella})"
        ));
        return Err("el instalador del servicio ha sido modificado; reinstala WinGestor".into());
    }

    let msiexec = util::variable("SystemRoot")
        .ok_or("no se encuentra la carpeta de Windows")?
        .join(r"System32\msiexec.exe");
    let proceso =
        elevado(&msiexec, &format!("/i \"{}\" /qn", msi.display())).map_err(|e| match e {
            ERROR_CANCELLED => "no se aceptó el aviso de permisos de Windows".to_owned(),
            e => format!("no se pudo lanzar msiexec (error {e})"),
        })?;
    let codigo = proceso.esperar();
    drop(abierto);
    registro::escribir(&format!(
        "Instalación del servicio: msiexec terminó con el código {codigo}"
    ));
    match codigo {
        0 | 3010 => Ok(()),
        c => Err(format!("msiexec terminó con el código {c}")),
    }
}

#[cfg(test)]
mod pruebas {
    #[test]
    fn huella_en_mayusculas() {
        assert_eq!(
            super::huella_de(b"abc"),
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
        );
    }
}
