//! El servicio se actualiza solo, una vez al día, desde las Releases de GitHub del repositorio con el que se
//! compiló (`WINGESTOR_GITHUB_REPOSITORY`; vacío = desactivado). Un administrador la desactiva con el valor DWORD
//! `Autoactualizar` = 0 en `HKLM\SOFTWARE\WinGestor\Servicio`. Así una versión nueva del servicio no vuelve a
//! pedir permiso de administrador al usuario.
//!
//! Seguridad: el servicio nunca instala un MSI que le pase la aplicación (eso permitiría a cualquier programa
//! del usuario ejecutar lo que quisiera como SYSTEM). Lo descarga él mismo por HTTPS, a una carpeta nueva que
//! solo SYSTEM y los administradores pueden modificar, comprueba su SHA-256 con el que publica GitHub y solo
//! instala versiones más nuevas que la suya.

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::limpieza::PREFIJO_DESCARGAS;
use crate::{BLOQUEO_WINGET, VERSION, registro, seguridad, sistema};

const PRIMERA_COMPROBACION: Duration = Duration::from_secs(10 * 60);
const INTERVALO: Duration = Duration::from_secs(24 * 60 * 60);
/// Más que suficiente para el MSI del servicio (unos pocos MB): nadie puede llenar el disco con la descarga.
const TAMANO_MAXIMO: u64 = 200 * 1024 * 1024;

/// "usuario/repositorio" de GitHub con el que se compiló, si es válido.
fn repositorio() -> Option<&'static str> {
    option_env!("WINGESTOR_GITHUB_REPOSITORY").filter(|r| repositorio_valido(r))
}

fn repositorio_valido(repo: &str) -> bool {
    let Some((usuario, nombre)) = repo.split_once('/') else { return false };
    !usuario.is_empty()
        && !nombre.is_empty()
        && usuario.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        && nombre.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

/// "1.2.3" → (1, 2, 3).
fn version(texto: &str) -> Option<(u32, u32, u32)> {
    let mut partes = texto.split('.').map(|p| p.parse::<u32>().ok());
    let v = (partes.next()??, partes.next()??, partes.next()??);
    partes.next().is_none().then_some(v)
}

/// "WinGestor.Servicio-1.2.3.msi" → (1, 2, 3).
fn version_del_msi(nombre: &str) -> Option<(u32, u32, u32)> {
    version(nombre.strip_prefix("WinGestor.Servicio-")?.strip_suffix(".msi")?)
}

/// Espera `tiempo`; false si el servicio se detiene antes.
async fn esperar(tiempo: Duration, cancelar: &CancellationToken) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(tiempo) => true,
        _ = cancelar.cancelled() => false,
    }
}

pub async fn ejecutar(cancelar: CancellationToken) {
    let Some(repo) = repositorio() else {
        registro::escribir(t!(
            "Autoactualización desactivada (compilado sin repositorio de GitHub)",
            "Self-update disabled (built without a GitHub repository)"
        ));
        return;
    };

    if !esperar(PRIMERA_COMPROBACION, &cancelar).await {
        return;
    }
    loop {
        // Un administrador puede desactivarla (se mira cada vez: no hace falta reiniciar el servicio).
        if sistema::ajuste("Autoactualizar") == Some(0) {
            registro::escribir(t!(
                "Autoactualización desactivada por el administrador",
                "Self-update disabled by the administrator"
            ));
        } else if let Err(e) = comprobar(repo, &cancelar).await
            && !cancelar.is_cancelled()
        {
            registro::escribir(&tf!("Autoactualización: {e}", "Self-update: {e}"));
        }
        if !esperar(INTERVALO, &cancelar).await {
            return;
        }
    }
}

struct Recurso {
    url: String,
    nombre: String,
    version: (u32, u32, u32),
    sha256: String,
}

async fn comprobar(repo: &str, cancelar: &CancellationToken) -> Result<(), String> {
    let cliente = reqwest::Client::builder()
        .timeout(Duration::from_secs(10 * 60))
        .user_agent(format!("WinGestor-Servicio/{VERSION}"))
        .build()
        .map_err(|e| e.to_string())?;

    let texto = cliente
        .get(format!("https://api.github.com/repos/{repo}/releases/latest"))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?
        .text()
        .await
        .map_err(|e| e.to_string())?;
    let json: serde_json::Value = serde_json::from_str(&texto).map_err(|e| e.to_string())?;

    // Recurso "WinGestor.Servicio-1.2.3.msi" con su "digest": "sha256:…".
    let recurso = json["assets"].as_array().into_iter().flatten().find_map(|a| {
        let nombre = a["name"].as_str()?;
        Some(Recurso {
            version: version_del_msi(nombre)?,
            url: a["browser_download_url"].as_str()?.to_owned(),
            sha256: a["digest"].as_str()?.strip_prefix("sha256:")?.to_owned(),
            nombre: nombre.to_owned(),
        })
    });
    let Some(recurso) = recurso else { return Ok(()) }; // Esta versión de WinGestor no trae el servicio.

    if recurso.version <= version(VERSION).ok_or(t!("versión propia no válida", "invalid own version"))? {
        return Ok(());
    }

    let prefijo = format!("https://github.com/{repo}/releases/download/").to_ascii_lowercase();
    if !recurso.url.to_ascii_lowercase().starts_with(&prefijo) {
        return Err(tf!("dirección de descarga inesperada: {}", "unexpected download address: {}", recurso.url));
    }

    // Carpeta temporal de SYSTEM con nombre aleatorio (nadie puede crearla antes) y solo para administradores.
    let carpeta =
        std::env::temp_dir().join(format!("{PREFIJO_DESCARGAS}{}", sistema::aleatorio_hex().map_err(|e| e.to_string())?));
    seguridad::crear_carpeta_protegida(&carpeta, true, true)
        .map_err(|e| tf!("no se pudo crear {}: {e}", "could not create {}: {e}", carpeta.display()))?;
    let resultado = descargar_e_instalar(&cliente, &recurso, &carpeta.join(&recurso.nombre), cancelar).await;
    // Si msiexec sigue en marcha necesita el MSI: la carpeta la borra el servicio nuevo al arrancar (limpieza.rs).
    if !matches!(resultado, Ok(Fin::Instalando)) {
        let _ = std::fs::remove_dir_all(&carpeta);
    }
    resultado.map(|_| ())
}

/// Cómo queda msiexec al volver de [`descargar_e_instalar`].
enum Fin {
    /// No se ha lanzado o ya ha terminado.
    Terminado,
    /// Está sustituyendo este servicio, que se está deteniendo.
    Instalando,
}

async fn descargar_e_instalar(
    cliente: &reqwest::Client,
    recurso: &Recurso,
    archivo: &Path,
    cancelar: &CancellationToken,
) -> Result<Fin, String> {
    registro::escribir(&tf!("Autoactualización: descargando {}", "Self-update: downloading {}", recurso.nombre));
    {
        let mut destino = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(archivo)
            .map_err(|e| e.to_string())?;
        let mut respuesta =
            cliente.get(&recurso.url).send().await.and_then(|r| r.error_for_status()).map_err(|e| e.to_string())?;
        let mut total = 0u64;
        while let Some(trozo) = respuesta.chunk().await.map_err(|e| e.to_string())? {
            total += trozo.len() as u64;
            if total > TAMANO_MAXIMO {
                return Err(tf!("{} es demasiado grande", "{} is too large", recurso.nombre));
            }
            destino.write_all(&trozo).map_err(|e| e.to_string())?;
        }
    }

    // Se mantiene abierto (solo lectura compartida) hasta que msiexec termina: nadie puede cambiarlo entre la
    // comprobación y la instalación.
    let mut bloqueo =
        OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(archivo).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let leidos = bloqueo.read(&mut buffer).map_err(|e| e.to_string())?;
        if leidos == 0 {
            break;
        }
        hash.update(&buffer[..leidos]);
    }
    let calculado: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if !calculado.eq_ignore_ascii_case(&recurso.sha256) {
        return Err(tf!(
            "el SHA-256 de {} no coincide con el publicado en GitHub; no se instala",
            "the SHA-256 of {} does not match the one published on GitHub; not installed",
            recurso.nombre
        ));
    }

    // Con la misma espera que las peticiones: no se reinstala en mitad de una actualización.
    let _cerrojo = tokio::select! {
        cerrojo = BLOQUEO_WINGET.lock() => cerrojo,
        _ = cancelar.cancelled() => return Ok(Fin::Terminado),
    };
    let (a, b, c) = recurso.version;
    registro::escribir(&tf!(
        "Autoactualización: instalando el servicio {a}.{b}.{c} (el servicio se reiniciará)",
        "Self-update: installing service {a}.{b}.{c} (the service will restart)"
    ));
    // En la carpeta de la descarga, no en la del registro: el MSI puede vaciar esa, y no puede con un archivo en uso.
    let registro_msi = archivo.with_extension("log");
    // Sin objeto de trabajo ni límite de tiempo: el MSI detiene este servicio para sustituirlo y msiexec tiene
    // que poder seguir aunque el servicio termine.
    let mut msiexec = tokio::process::Command::new(sistema::programa_del_sistema("msiexec.exe"))
        .arg("/i")
        .arg(archivo)
        .args(["/qn", "/norestart", "/l*v"])
        .arg(&registro_msi)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| tf!("no se pudo iniciar msiexec: {e}", "could not start msiexec: {e}"))?;
    // Si llegamos al final y msiexec ya terminó, es que ha fallado (si no, el MSI habría reiniciado el servicio).
    let codigo = tokio::select! {
        estado = msiexec.wait() => estado.map_err(|e| e.to_string())?.code().unwrap_or(-1),
        _ = cancelar.cancelled() => return Ok(Fin::Instalando),
    };
    drop(bloqueo);
    // La carpeta de la descarga se borra al volver: se guarda una copia para saber por qué ha fallado.
    let copia = registro::carpeta().join(format!("msiexec-{a}.{b}.{c}.log"));
    let _ = std::fs::copy(&registro_msi, &copia);
    registro::escribir(&tf!(
        "Autoactualización: msiexec terminó con el código {codigo} (registro: {})",
        "Self-update: msiexec exited with code {codigo} (log: {})",
        copia.display()
    ));
    Ok(Fin::Terminado)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn repositorios() {
        assert!(repositorio_valido("umbralcero/WinGestor"));
        assert!(repositorio_valido("a-b/c.d_e"));
        assert!(!repositorio_valido("umbralcero"));
        assert!(!repositorio_valido("a/b/c"));
        assert!(!repositorio_valido("/b"));
        assert!(!repositorio_valido("a/"));
        assert!(!repositorio_valido("a b/c"));
        assert!(!repositorio_valido("a/../c?x"));
    }

    #[test]
    fn versiones() {
        assert_eq!(version_del_msi("WinGestor.Servicio-1.3.0.msi"), Some((1, 3, 0)));
        assert_eq!(version_del_msi("WinGestor.Servicio-1.10.2.msi"), Some((1, 10, 2)));
        assert_eq!(version_del_msi("WinGestor-1.3.0.msi"), None);
        assert_eq!(version_del_msi("WinGestor.Servicio-1.3.msi"), None);
        assert_eq!(version_del_msi("WinGestor.Servicio-1.3.0.1.msi"), None);
        assert!(version("1.10.0") > version("1.9.9"));
        assert!(version(VERSION).is_some());
    }
}
