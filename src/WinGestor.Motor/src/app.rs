//! Autoactualización de WinGestor desde las Releases de GitHub.
//!
//! Busca la última release del repositorio con el que se compiló (`WINGESTOR_GITHUB_REPOSITORY`; vacío = desactivada).
//! Si es más nueva, descarga su `WinGestor-x.y.z.msi`, comprueba la huella SHA-256 que publica GitHub para ese archivo
//! y lo instala con msiexec en silencio (por usuario, sin administrador). Windows no hace dos instalaciones a la vez:
//! antes se espera a que acabe la que haya (p. ej. la del servicio). El icono lo cierra y lo vuelve a arrancar el MSI
//! cuando de verdad va a sustituir los archivos: si la instalación no llega a empezar, sigue en marcha.

use std::io::Read;
use std::path::PathBuf;
use std::time::{Duration, Instant};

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

/// Mutex de Windows Installer: está tomado mientras hay una instalación en marcha.
const INSTALADOR_DE_WINDOWS: &str = r"Global\_MSIExecute";
/// Lo que se espera, con la descarga ya hecha, a que acabe otra instalación.
const ESPERA_INSTALADOR: Duration = Duration::from_secs(10 * 60);

/// ¿Hay otra instalación en marcha? Con ella, msiexec terminaría enseguida sin instalar nada (código 1618).
pub fn instalador_ocupado() -> bool {
    mutex_tomado(INSTALADOR_DE_WINDOWS)
}

fn mutex_tomado(nombre: &str) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
    use windows_sys::Win32::System::Threading::{OpenMutexW, ReleaseMutex, WaitForSingleObject};
    // SAFETY: nombre terminado en cero; el handle se cierra aquí y, si se llega a tomar, se suelta enseguida.
    unsafe {
        let mutex = OpenMutexW(SYNCHRONIZE, 0, ancho(nombre).as_ptr());
        if mutex.is_null() {
            return false;
        }
        let tomado = WaitForSingleObject(mutex, 0) == WAIT_TIMEOUT;
        if !tomado {
            ReleaseMutex(mutex);
        }
        CloseHandle(mutex);
        tomado
    }
}

/// Espera a que `ocupado` deje de cumplirse. False si se pasa de `limite`.
fn esperar_turno(ocupado: impl Fn() -> bool, limite: Duration, cada: Duration) -> bool {
    let inicio = Instant::now();
    while ocupado() {
        if inicio.elapsed() >= limite {
            return false;
        }
        std::thread::sleep(cada);
    }
    true
}

/// Descarga el MSI, comprueba su huella y lo instala. Quien llama debe cerrarse justo después, para que msiexec
/// pueda sustituir los ejecutables. El MSI cierra el icono y lo vuelve a arrancar; con `ventana`, también vuelve a abrir
/// la ventana.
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

    if instalador_ocupado() {
        progreso(t!(
            "Esperando a que termine otra instalación…",
            "Waiting for another installation to finish…"
        ));
        if !esperar_turno(
            instalador_ocupado,
            ESPERA_INSTALADOR,
            Duration::from_secs(2),
        ) {
            let _ = std::fs::remove_file(&archivo);
            return Err(t!(
                "hay otra instalación en marcha; prueba cuando termine",
                "another installation is in progress; try again when it finishes"
            )
            .to_owned());
        }
    }

    registro::escribir(&tf!(
        "Actualizando WinGestor {} → {}",
        "Updating WinGestor {} → {}",
        util::VERSION,
        v.version
    ));
    let relanzar = if ventana {
        "ABRIRVENTANA=1"
    } else {
        "RELANZARAGENTE=1"
    };
    std::process::Command::new("msiexec.exe")
        .arg("/i")
        .arg(&archivo)
        .args(["/qn", relanzar])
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
    fn sabe_si_otro_tiene_el_mutex() {
        use std::sync::mpsc;
        use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex};
        let nombre = format!(r"Local\WinGestor.Prueba.{}", util::aleatorio());
        assert!(!mutex_tomado(&nombre));

        let (tomado, espera_tomado) = mpsc::channel();
        let (soltar, espera_soltar) = mpsc::channel::<()>();
        let (suelto, espera_suelto) = mpsc::channel();
        let (acabar, espera_acabar) = mpsc::channel::<()>();
        let ancho_nombre = ancho(&nombre);
        // El mutex es del hilo que lo toma: hace falta otro para verlo ocupado.
        let hilo = std::thread::spawn(move || {
            // SAFETY: nombre terminado en cero; el mutex se suelta en el mismo hilo y se cierra al acabar el proceso.
            unsafe {
                let mutex = CreateMutexW(std::ptr::null(), 1, ancho_nombre.as_ptr());
                tomado.send(()).unwrap();
                espera_soltar.recv().unwrap();
                ReleaseMutex(mutex);
            }
            suelto.send(()).unwrap();
            espera_acabar.recv().unwrap();
        });
        espera_tomado.recv().unwrap();
        assert!(mutex_tomado(&nombre));
        soltar.send(()).unwrap();
        espera_suelto.recv().unwrap();
        // Existe pero nadie lo tiene; mirarlo no lo deja tomado.
        assert!(!mutex_tomado(&nombre));
        assert!(!mutex_tomado(&nombre));
        acabar.send(()).unwrap();
        hilo.join().unwrap();
    }

    #[test]
    fn espera_su_turno_y_se_cansa() {
        let veces = std::cell::Cell::new(0);
        let ocupado = || {
            veces.set(veces.get() + 1);
            veces.get() < 4
        };
        let cada = Duration::from_millis(1);
        assert!(esperar_turno(ocupado, Duration::from_secs(60), cada));
        assert_eq!(veces.get(), 4);
        assert!(!esperar_turno(|| true, Duration::from_millis(5), cada));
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
