//! Autoactualización de WinGestor desde las Releases de GitHub.
//!
//! Busca la última release del repositorio con el que se compiló (`WINGESTOR_GITHUB_REPOSITORY`; vacío = desactivada).
//! Si es más nueva, descarga su `WinGestor-x.y.z.msi`, comprueba la huella SHA-256 que publica GitHub para ese archivo
//! y lo instala con msiexec en silencio (por usuario, sin administrador). Antes pide al icono que se cierre; el MSI lo
//! vuelve a arrancar.

use std::io::Read;
use std::path::PathBuf;

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::modelo::version;
use crate::util::{self, ancho};
use crate::{http, registro};

/// "usuario/repositorio", o None si no se compiló con uno (entonces no se comprueba nada).
pub fn repositorio() -> Option<&'static str> {
    option_env!("WINGESTOR_GITHUB_REPOSITORY").filter(|r| r.contains('/'))
}

#[derive(Debug, Clone)]
pub struct Version {
    pub version: String,
    pub url: String,
    pub sha256: Option<String>,
}

/// La release más nueva si es posterior a la versión en marcha; None si no hay o no se puede saber.
pub fn buscar() -> Option<Version> {
    let repositorio = repositorio()?;
    let texto = match http::texto(&format!(
        "https://api.github.com/repos/{repositorio}/releases/latest"
    )) {
        Ok(t) => t,
        Err(e) => {
            registro::escribir(&tf!(
                "No se pudo comprobar si hay versión nueva de WinGestor: {e}",
                "Could not check for a new version of WinGestor: {e}"
            ));
            return None;
        }
    };
    elegir(&serde_json::from_str(&texto).ok()?, util::VERSION)
}

/// Del JSON de una release, el MSI de la app si es más nuevo que `actual`.
fn elegir(release: &Value, actual: &str) -> Option<Version> {
    let etiqueta = release
        .get("tag_name")?
        .as_str()?
        .trim_start_matches(['v', 'V']);
    if etiqueta.split('.').any(|p| p.parse::<u64>().is_err())
        || version::comparar(etiqueta, actual) != std::cmp::Ordering::Greater
    {
        return None;
    }
    let nombre_msi = |n: &str| {
        n.len() > "WinGestor-.msi".len()
            && n.to_lowercase().starts_with("wingestor-")
            && n.to_lowercase().ends_with(".msi")
            && n["WinGestor-".len()..n.len() - 4]
                .chars()
                .all(|c| c.is_ascii_digit() || c == '.')
    };
    release.get("assets")?.as_array()?.iter().find_map(|a| {
        let nombre = a.get("name")?.as_str()?;
        if !nombre_msi(nombre) {
            return None;
        }
        // GitHub publica "digest": "sha256:…" de cada archivo subido a una release.
        let sha256 = a
            .get("digest")
            .and_then(Value::as_str)
            .and_then(|d| {
                d.strip_prefix("sha256:")
                    .or_else(|| d.strip_prefix("SHA256:"))
            })
            .map(str::to_uppercase);
        Some(Version {
            version: etiqueta.to_owned(),
            url: a.get("browser_download_url")?.as_str()?.to_owned(),
            sha256,
        })
    })
}

/// Pide al icono que se cierre (la señal con nombre que también usa el instalador). True si había uno escuchando.
pub fn pedir_salida_al_icono() -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent};
    // SAFETY: nombre terminado en cero; el handle se cierra aquí.
    unsafe {
        let senal = OpenEventW(
            EVENT_MODIFY_STATE,
            0,
            ancho(r"Local\WinGestor.Agente.Salir").as_ptr(),
        );
        if senal.is_null() {
            return false;
        }
        SetEvent(senal);
        CloseHandle(senal);
        true
    }
}

/// Descarga el MSI, comprueba su huella y lo instala. Quien llama debe cerrarse justo después (el icono le pedirá que
/// salga), para que msiexec pueda sustituir los ejecutables. Con `ventana`, el MSI vuelve a abrir la ventana al
/// terminar (y el icono, si estaba en marcha).
pub fn instalar(v: &Version, ventana: bool, progreso: &dyn Fn(&str)) -> Result<(), String> {
    let Some(esperada) = v.sha256.as_deref() else {
        return Err(t!(
            "la release no indica la huella SHA-256 del instalador; no se instala por \
                 seguridad",
            "the release does not include the installer's SHA-256 hash; not installed for \
                 safety"
        )
        .to_owned());
    };
    progreso(&tf!(
        "Descargando WinGestor {}…",
        "Downloading WinGestor {}…",
        v.version
    ));
    let archivo: PathBuf =
        std::env::temp_dir().join(format!("WinGestor-{}-{}.msi", v.version, util::aleatorio()));
    let mut respuesta = http::cliente()
        .get(&v.url)
        .call()
        .map_err(|e| e.to_string())?;
    let mut datos = Vec::new();
    respuesta
        .body_mut()
        .with_config()
        .limit(200 * 1024 * 1024)
        .reader()
        .read_to_end(&mut datos)
        .map_err(|e| e.to_string())?;

    progreso(t!("Comprobando la descarga…", "Verifying the download…"));
    let huella: String = Sha256::digest(&datos)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect();
    if !huella.eq_ignore_ascii_case(esperada) {
        return Err(t!(
            "la huella SHA-256 de la descarga no coincide con la publicada; se ha descartado",
            "the download's SHA-256 hash does not match the published one; it was discarded"
        )
        .to_owned());
    }
    std::fs::write(&archivo, &datos).map_err(|e| e.to_string())?;

    registro::escribir(&tf!(
        "Actualizando WinGestor {} → {}",
        "Updating WinGestor {} → {}",
        util::VERSION,
        v.version
    ));
    let icono = pedir_salida_al_icono();
    let mut propiedades = vec!["/qn"];
    if icono || !ventana {
        propiedades.push("RELANZARAGENTE=1");
    }
    if ventana {
        propiedades.push("ABRIRVENTANA=1");
    }
    std::process::Command::new("msiexec.exe")
        .arg("/i")
        .arg(&archivo)
        .args(propiedades)
        .spawn()
        .map(|_| ())
        .map_err(|e| {
            tf!(
                "no se pudo lanzar msiexec: {e}",
                "could not start msiexec: {e}"
            )
        })
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use serde_json::json;

    fn release(etiqueta: &str) -> Value {
        json!({
            "tag_name": etiqueta,
            "assets": [
                {"name": "WinGestor.Servicio-1.4.0.msi", "browser_download_url": "https://x/s.msi", "digest": "sha256:aa"},
                {"name": "WinGestor-9.0.0.msi", "browser_download_url": "https://x/a.msi", "digest": "sha256:abcd"}
            ]
        })
    }

    #[test]
    fn elige_el_msi_de_la_app() {
        let v = elegir(&release("v9.0.0"), "1.16.0").unwrap();
        assert_eq!(v.version, "9.0.0");
        assert_eq!(v.url, "https://x/a.msi");
        assert_eq!(v.sha256.as_deref(), Some("ABCD"));
    }

    #[test]
    fn nada_si_no_es_mas_nueva() {
        assert!(elegir(&release("v1.16.0"), "1.16.0").is_none());
        assert!(elegir(&release("v1.2.0"), "1.16.0").is_none());
        assert!(elegir(&release("nueva"), "1.16.0").is_none());
    }
}
