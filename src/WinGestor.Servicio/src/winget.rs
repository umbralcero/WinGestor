//! winget como SYSTEM. El alias "winget" de `%LOCALAPPDATA%\Microsoft\WindowsApps` solo existe para los
//! usuarios, así que se llama a winget.exe por su ruta completa dentro del paquete App Installer (igual que
//! hace Intune), con esa carpeta como directorio de trabajo para que encuentre sus bibliotecas.

use std::path::PathBuf;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::{procesos, registro};

const TIEMPO_CONSULTA: Duration = Duration::from_secs(10 * 60);
const TIEMPO_INSTALACION: Duration = Duration::from_secs(60 * 60);

/// winget.exe de la versión más reciente de App Installer, o None si no está.
pub fn buscar() -> Option<PathBuf> {
    let raiz = PathBuf::from(std::env::var_os("ProgramFiles")?).join("WindowsApps");
    match std::fs::read_dir(&raiz) {
        Ok(entradas) => entradas
            .flatten()
            .filter_map(|entrada| {
                let version = version_de_carpeta(entrada.file_name().to_str()?)?;
                let exe = entrada.path().join("winget.exe");
                exe.is_file().then_some((version, exe))
            })
            .max_by(|a, b| a.0.cmp(&b.0))
            .map(|(_, exe)| exe),
        Err(_) => {
            // Un usuario normal no puede listar WindowsApps (SYSTEM sí). Para probar con --consola se usa su alias.
            let alias = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Microsoft\WindowsApps\winget.exe");
            (registro::en_consola() && alias.is_file()).then_some(alias)
        }
    }
}

/// Ruta de winget.exe para el registro.
pub fn descripcion() -> String {
    buscar().map_or_else(|| t!("no encontrado", "not found").to_owned(), |exe| exe.display().to_string())
}

/// "Microsoft.DesktopAppInstaller_1.30.320.0_x64__8wekyb3d8bbwe" → [1, 30, 320, 0].
fn version_de_carpeta(nombre: &str) -> Option<[u32; 4]> {
    let version = nombre
        .strip_prefix("Microsoft.DesktopAppInstaller_")?
        .strip_suffix("_x64__8wekyb3d8bbwe")?;
    let partes: Vec<u32> = version.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    if !(2..=4).contains(&partes.len()) {
        return None;
    }
    let mut v = [0; 4];
    v[..partes.len()].copy_from_slice(&partes);
    Some(v)
}

pub async fn version(cancelar: &CancellationToken) -> String {
    match ejecutar(&["--version"], TIEMPO_CONSULTA, cancelar).await {
        Ok(s) if s.codigo == 0 => s.salida.trim().to_owned(),
        _ => t!("desconocida", "unknown").to_owned(),
    }
}

/// True si el paquete está instalado (solo se actualiza lo que ya hay; nunca se instala nada nuevo).
pub async fn esta_instalado(id: &str, cancelar: &CancellationToken) -> Result<bool, String> {
    let s = ejecutar(
        &["list", "--id", id, "--exact", "--source", "winget", "--accept-source-agreements", "--disable-interactivity"],
        TIEMPO_CONSULTA,
        cancelar,
    )
    .await?;
    Ok(s.codigo == 0)
}

/// Actualiza un paquete instalado. Devuelve Err con el motivo si falla.
pub async fn actualizar(id: &str, cancelar: &CancellationToken) -> Result<(), String> {
    let s = ejecutar(
        &[
            "upgrade",
            "--id",
            id,
            "--exact",
            "--source",
            "winget",
            "--silent",
            "--accept-source-agreements",
            "--accept-package-agreements",
            "--disable-interactivity",
        ],
        TIEMPO_INSTALACION,
        cancelar,
    )
    .await?;
    if s.codigo == 0 {
        return Ok(());
    }

    let hex = format!("0x{:08X}", s.codigo as u32);
    let salida = s.todo();
    let lineas = lineas(&salida);
    let ultimas = &lineas[lineas.len().saturating_sub(15)..];
    registro::escribir(&tf!(
        "Salida de winget ({id}, {hex}):\r\n  {}",
        "winget output ({id}, {hex}):\r\n  {}",
        ultimas.join("\r\n  ")
    ));

    let descripcion = describir(&hex, cancelar).await;
    let ultima = lineas.last();
    let mut mensaje = tf!("winget terminó con el código {hex}", "winget exited with code {hex}");
    if let Some(d) = &descripcion {
        mensaje.push_str(&format!(": {d}"));
    }
    if let Some(u) = ultima.filter(|u| Some(*u) != descripcion.as_ref()) {
        mensaje.push_str(&format!(" ({u})"));
    }
    Err(mensaje)
}

/// Descripción del código de error ("winget error 0x8A150006").
async fn describir(hex: &str, cancelar: &CancellationToken) -> Option<String> {
    // "winget error" no termina con 0 aunque encuentre el código: se usa su salida tal cual.
    let s = ejecutar(&["error", hex], TIEMPO_CONSULTA, cancelar).await.ok()?;
    lineas(&s.todo()).pop()
}

async fn ejecutar(
    argumentos: &[&str],
    limite: Duration,
    cancelar: &CancellationToken,
) -> Result<procesos::Salida, String> {
    let exe = buscar().ok_or(t!(
        "no se encuentra winget (App Installer) en este equipo",
        "winget (App Installer) was not found on this PC"
    ))?;
    let carpeta = exe.parent().map(|p| p.to_path_buf());
    procesos::ejecutar(&exe, argumentos, carpeta.as_deref(), limite, cancelar).await
}

/// Líneas con texto, sin barras de progreso ni símbolos de espera.
fn lineas(salida: &str) -> Vec<String> {
    salida
        .split('\n')
        // Fin de línea "\r\n" fuera; de lo que queda, lo que hay tras el último "\r" (la barra de progreso
        // se reescribe con "\r" en la misma línea).
        .map(|l| l.trim_end_matches('\r').rsplit('\r').next().unwrap_or(""))
        .map(|l| sin_progreso(l).trim().to_owned())
        .filter(|l| l.chars().count() > 1)
        .collect()
}

/// Quita las barras de progreso de winget ("██████▒▒▒ 2 MB / 5 MB") y los símbolos de espera ("-", "\", "|", "/").
fn sin_progreso(linea: &str) -> &str {
    let es_progreso = |c: char| matches!(c, '█' | '▒' | '-' | '\\' | '|' | '/');
    let caracteres: Vec<(usize, char)> = linea.char_indices().collect();
    for (i, &(posicion, c)) in caracteres.iter().enumerate() {
        if es_progreso(c) && caracteres.get(i + 1).is_some_and(|&(_, s)| es_progreso(s)) {
            return &linea[..posicion];
        }
        if i == 0 && matches!(c, '-' | '\\' | '|' | '/') && linea[c.len_utf8()..].trim().is_empty() {
            return "";
        }
    }
    linea
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn carpetas_de_app_installer() {
        assert_eq!(
            version_de_carpeta("Microsoft.DesktopAppInstaller_1.30.320.0_x64__8wekyb3d8bbwe"),
            Some([1, 30, 320, 0])
        );
        assert_eq!(version_de_carpeta("Microsoft.DesktopAppInstaller_1.9_x64__8wekyb3d8bbwe"), Some([1, 9, 0, 0]));
        assert!(
            version_de_carpeta("Microsoft.DesktopAppInstaller_1.30.320.0_x64__8wekyb3d8bbwe")
                > version_de_carpeta("Microsoft.DesktopAppInstaller_1.9.1.0_x64__8wekyb3d8bbwe")
        );
        assert_eq!(version_de_carpeta("Microsoft.DesktopAppInstaller_1.30.320.0_arm64__8wekyb3d8bbwe"), None);
        assert_eq!(version_de_carpeta("Microsoft.DesktopAppInstaller_x_x64__8wekyb3d8bbwe"), None);
        assert_eq!(version_de_carpeta("Otro_1.0.0.0_x64__8wekyb3d8bbwe"), None);
    }

    #[test]
    fn lineas_sin_progreso() {
        let salida = "   - \r   \\ \r\nEncontrado OBS Studio [OBSProject.OBSStudio] Versión 32.0.0\r\n\
                      ██████████████▒▒▒▒▒▒  100 MB / 150 MB\r██████████████████████  150 MB / 150 MB\r\n\
                      El instalador falló con el código de salida: 6\r\n|\r\n";
        assert_eq!(
            lineas(salida),
            vec![
                "Encontrado OBS Studio [OBSProject.OBSStudio] Versión 32.0.0",
                "El instalador falló con el código de salida: 6",
            ]
        );
        assert_eq!(sin_progreso("Instalado correctamente"), "Instalado correctamente");
        // Dos símbolos seguidos cortan la línea.
        assert_eq!(sin_progreso("Descargando https://x/y"), "Descargando https:");
        assert_eq!(sin_progreso("- "), "");
    }
}
