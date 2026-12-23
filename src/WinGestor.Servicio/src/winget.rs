//! winget como SYSTEM. El alias "winget" de `%LOCALAPPDATA%\Microsoft\WindowsApps` solo existe para los
//! usuarios, así que se llama a winget.exe por su ruta completa dentro del paquete App Installer (igual que
//! hace Intune), con esa carpeta como directorio de trabajo para que encuentre sus bibliotecas. Las de Visual C++
//! van en otro paquete de WindowsApps del que depende App Installer: se añade al PATH de winget.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::{procesos, registro};

const TIEMPO_CONSULTA: Duration = Duration::from_secs(10 * 60);
const TIEMPO_INSTALACION: Duration = Duration::from_secs(60 * 60);

const APP_INSTALLER: &str = "Microsoft.DesktopAppInstaller_";
/// Bibliotecas de Visual C++ para programas de escritorio (msvcp140.dll, vcruntime140.dll…).
const BIBLIOTECAS_VC: &str = "Microsoft.VCLibs.140.00.UWPDesktop_";

/// "No se encontró ningún paquete instalado que coincida" (APPINSTALLER_CLI_ERROR_NO_APPLICATIONS_FOUND).
const NO_ENCONTRADO: i32 = 0x8A15_0014_u32 as i32;
/// Falta una DLL al arrancar el programa (STATUS_DLL_NOT_FOUND).
const FALTA_DLL: i32 = 0xC000_0135_u32 as i32;

/// winget.exe de la versión más reciente de App Installer, o None si no está.
pub fn buscar() -> Option<PathBuf> {
    match mas_reciente(APP_INSTALLER, "winget.exe") {
        Ok(exe) => exe,
        Err(_) => {
            // Un usuario normal no puede listar WindowsApps (SYSTEM sí). Para probar con --consola se usa su alias.
            let alias = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Microsoft\WindowsApps\winget.exe");
            (registro::en_consola() && alias.is_file()).then_some(alias)
        }
    }
}

/// `archivo` en la versión más reciente del paquete de WindowsApps que empieza por `paquete`. En esa carpeta solo
/// escribe Windows (TrustedInstaller). Error si no se puede listar.
fn mas_reciente(paquete: &str, archivo: &str) -> std::io::Result<Option<PathBuf>> {
    let raiz = PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default()).join("WindowsApps");
    Ok(std::fs::read_dir(&raiz)?
        .flatten()
        .filter_map(|entrada| {
            let version = version_de_carpeta(paquete, entrada.file_name().to_str()?)?;
            let ruta = entrada.path().join(archivo);
            ruta.is_file().then_some((version, ruta))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, ruta)| ruta))
}

/// PATH para winget con las bibliotecas de Visual C++ al final: las del equipo, si están instaladas, van antes.
fn path_con_bibliotecas() -> Option<OsString> {
    let dll = mas_reciente(BIBLIOTECAS_VC, "vcruntime140.dll").ok()??;
    let mut path = std::env::var_os("PATH").unwrap_or_default();
    path.push(";");
    path.push(dll.parent()?);
    Some(path)
}

/// Ruta de winget.exe para el registro.
pub fn descripcion() -> String {
    buscar().map_or_else(|| t!("no encontrado", "not found").to_owned(), |exe| exe.display().to_string())
}

/// "Microsoft.DesktopAppInstaller_1.30.320.0_x64__8wekyb3d8bbwe" → [1, 30, 320, 0].
fn version_de_carpeta(paquete: &str, nombre: &str) -> Option<[u32; 4]> {
    let version = nombre
        .strip_prefix(paquete)?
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
        Ok(s) => format!("{} ({})", t!("desconocida", "unknown"), motivo(s.codigo)),
        Err(e) => format!("{} ({e})", t!("desconocida", "unknown")),
    }
}

/// Por qué ha terminado winget con ese código.
fn motivo(codigo: i32) -> String {
    let hex = format!("0x{:08X}", codigo as u32);
    if codigo == FALTA_DLL {
        return tf!(
            "winget no puede arrancar con la cuenta del sistema ({hex}): faltan las bibliotecas de Visual C++. Instala \
             «Microsoft Visual C++ Redistributable (x64)»",
            "winget cannot start with the system account ({hex}): the Visual C++ libraries are missing. Install \
             “Microsoft Visual C++ Redistributable (x64)”"
        );
    }
    tf!("winget terminó con el código {hex}", "winget exited with code {hex}")
}

/// True si el paquete está instalado (solo se actualiza lo que ya hay; nunca se instala nada nuevo). Err si winget no
/// ha podido decirlo.
pub async fn esta_instalado(id: &str, cancelar: &CancellationToken) -> Result<bool, String> {
    let s = ejecutar(
        &["list", "--id", id, "--exact", "--source", "winget", "--accept-source-agreements", "--disable-interactivity"],
        TIEMPO_CONSULTA,
        cancelar,
    )
    .await?;
    match s.codigo {
        0 => Ok(true),
        NO_ENCONTRADO => Ok(false),
        otro => Err(motivo(otro)),
    }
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
    let mut mensaje = motivo(s.codigo);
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
    procesos::ejecutar(&exe, argumentos, carpeta.as_deref(), path_con_bibliotecas(), limite, cancelar).await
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
    fn carpetas_de_paquetes() {
        let version_de_carpeta = |n: &str| super::version_de_carpeta(APP_INSTALLER, n);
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
        // Las bibliotecas de escritorio, no las de las aplicaciones de la Store (Microsoft.VCLibs.140.00).
        let vc = |n: &str| super::version_de_carpeta(BIBLIOTECAS_VC, n);
        assert_eq!(
            vc("Microsoft.VCLibs.140.00.UWPDesktop_14.0.33728.0_x64__8wekyb3d8bbwe"),
            Some([14, 0, 33728, 0])
        );
        assert_eq!(vc("Microsoft.VCLibs.140.00_14.0.33519.0_x64__8wekyb3d8bbwe"), None);
        assert_eq!(vc("Microsoft.VCLibs.140.00.UWPDesktop_14.0.33728.0_x86__8wekyb3d8bbwe"), None);
    }

    #[test]
    fn motivos() {
        assert!(motivo(FALTA_DLL).contains("0xC0000135") && motivo(FALTA_DLL).contains("Visual C++"));
        assert_eq!(motivo(NO_ENCONTRADO), "winget terminó con el código 0x8A150014");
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
