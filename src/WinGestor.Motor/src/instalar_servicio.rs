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
                t!(
                    "Servicio de WinGestor instalado",
                    "WinGestor service installed"
                ),
                t!(
                    "Los programas de todo el equipo se actualizarán solos, sin avisos de UAC.",
                    "Programs installed for all users will update automatically, without UAC \
                     prompts."
                ),
                false,
            );
            0
        }
        Err(e) => {
            registro::escribir(&tf!(
                "No se ha instalado el servicio: {e}",
                "The service was not installed: {e}"
            ));
            canal::avisar(
                t!(
                    "No se ha instalado el servicio",
                    "The service was not installed"
                ),
                &e,
                true,
            );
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
        return Err(t!(
            "no se encuentra el instalador del servicio junto a WinGestor",
            "the service installer was not found next to WinGestor"
        )
        .into());
    }
    let esperada = HUELLA.filter(|h| h.len() == 64).ok_or(t!(
        "este WinGestor no lleva la huella del instalador del servicio (compilación de \
             desarrollo)",
        "this copy of WinGestor does not include the service installer's hash (development \
             build)"
    ))?;

    // El MSI está en la carpeta del usuario, que cualquier programa suyo puede modificar, y el aviso de UAC solo dice
    // "Instalador de Windows". Por eso: se abre impidiendo que nadie lo cambie o lo sustituya, se comprueba su huella
    // con la grabada en este .exe y se mantiene abierto mientras se instala.
    let mut abierto = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&msi)
        .map_err(|e| {
            tf!(
                "no se pudo abrir el instalador del servicio: {e}",
                "could not open the service installer: {e}"
            )
        })?;
    let mut datos = Vec::new();
    abierto.read_to_end(&mut datos).map_err(|e| {
        tf!(
            "no se pudo leer el instalador del servicio: {e}",
            "could not read the service installer: {e}"
        )
    })?;
    let huella = huella_de(&datos);
    drop(datos);
    if !huella.eq_ignore_ascii_case(esperada) {
        registro::escribir(&tf!(
            "Instalación del servicio rechazada: la huella del MSI no coincide ({huella})",
            "Service installation rejected: the MSI hash does not match ({huella})"
        ));
        return Err(t!(
            "el instalador del servicio ha sido modificado; reinstala WinGestor",
            "the service installer has been modified; reinstall WinGestor"
        )
        .into());
    }

    let msiexec = util::variable("SystemRoot")
        .ok_or(t!(
            "no se encuentra la carpeta de Windows",
            "the Windows folder was not found"
        ))?
        .join(r"System32\msiexec.exe");
    let proceso =
        elevado(&msiexec, &format!("/i \"{}\" /qn", msi.display())).map_err(|e| match e {
            ERROR_CANCELLED => t!(
                "no se aceptó el aviso de permisos de Windows",
                "the Windows permission prompt was declined"
            )
            .to_owned(),
            e => tf!(
                "no se pudo lanzar msiexec (error {e})",
                "could not start msiexec (error {e})"
            ),
        })?;
    let codigo = proceso.esperar();
    drop(abierto);
    registro::escribir(&tf!(
        "Instalación del servicio: msiexec terminó con el código {codigo}",
        "Service installation: msiexec exited with code {codigo}"
    ));
    match codigo {
        0 | 3010 => Ok(()),
        c => Err(tf!(
            "msiexec terminó con el código {c}",
            "msiexec exited with code {c}"
        )),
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
