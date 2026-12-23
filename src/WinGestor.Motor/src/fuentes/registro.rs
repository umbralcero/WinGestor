//! Programas registrados en "Aplicaciones instaladas" (claves Uninstall del registro). Detecta casi todo lo
//! instalado con un instalador, esté o no en winget.

use std::collections::HashSet;
use std::path::Path;

use crate::carpetas;
use crate::claves::{self, Clave, Raiz, Vista};
use crate::modelo::{Fuente, Paquete};
use crate::util;

const DESINSTALAR: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

pub fn cargar() -> Result<Vec<Paquete>, String> {
    let mut paquetes = Vec::new();
    let mut vistos = HashSet::new();
    for (raiz, vista) in [
        (Raiz::Equipo, Vista::Bits64),
        (Raiz::Equipo, Vista::Bits32),
        (Raiz::Usuario, Vista::Predeterminada),
    ] {
        let Some(lista) = Clave::abrir(raiz, DESINSTALAR, vista) else {
            continue;
        };
        for nombre_clave in lista.subclaves() {
            let Some(clave) = lista.subclave(&nombre_clave) else {
                continue;
            };
            if !visible(&clave) {
                continue;
            }
            let nombre = clave
                .texto("DisplayName")
                .unwrap_or_default()
                .trim()
                .to_owned();
            let version = clave.texto("DisplayVersion");
            if !vistos.insert(format!(
                "{}|{}",
                nombre.to_lowercase(),
                version.as_deref().unwrap_or_default()
            )) {
                continue;
            }
            let desinstalar = clave.texto("UninstallString");
            paquetes.push(Paquete {
                carpeta: carpeta_de(&clave, desinstalar.as_deref()),
                nombre,
                version,
                editor: clave.texto("Publisher"),
                tamano_kb: clave.numero("EstimatedSize").map(u64::from),
                equipo: Some(raiz == Raiz::Equipo),
                fuente: Some(Fuente::Registro),
                desinstalable: desinstalar.as_deref().is_some_and(|d| !d.trim().is_empty())
                    && clave.numero("NoRemove") != Some(1),
                dato: desinstalar,
                ..Default::default()
            });
        }
    }
    Ok(paquetes)
}

/// Mismo criterio que usa Windows para ocultar componentes y parches.
fn visible(clave: &Clave) -> bool {
    clave
        .texto("DisplayName")
        .is_some_and(|n| !n.trim().is_empty())
        && clave.numero("SystemComponent") != Some(1)
        && !clave.tiene("ParentKeyName")
        && !matches!(
            clave.texto("ReleaseType").as_deref(),
            Some("Update" | "Hotfix" | "Security Update")
        )
}

/// Carpeta del programa (sirve para saber si está abierto antes de actualizarlo). Solo un tercio de los programas
/// rellena InstallLocation; si falta, se deduce de la ruta del icono o del desinstalador.
fn carpeta_de(clave: &Clave, desinstalar: Option<&str>) -> Option<String> {
    if let Some(lugar) = limpiar(clave.texto("InstallLocation").as_deref()) {
        return Some(lugar);
    }
    let mut carpetas_vistas: Vec<String> = Vec::new();
    for archivo in [clave.texto("DisplayIcon"), desinstalar.map(str::to_owned)]
        .into_iter()
        .flatten()
    {
        if archivo.trim().is_empty() {
            continue;
        }
        let exe = if util::buscar(&archivo, ".exe").is_some() {
            separar_orden(&archivo).0
        } else {
            archivo.split(',').next().unwrap_or_default().to_owned()
        };
        if let Some(ruta) = limpiar(Some(&exe))
            && let Some(carpeta) = Path::new(&ruta)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
            && carpetas::es_propia(Some(&carpeta))
        {
            carpetas_vistas.push(carpeta);
        }
    }
    // El icono suele estar en una subcarpeta (OBS: obs-studio\bin\64bit) y el desinstalador en la raíz del programa:
    // si una contiene a la otra, la de fuera (así se ven también sus DLL de otras subcarpetas).
    if let [icono, desinstalador] = carpetas_vistas.as_slice()
        && carpetas::normalizar(icono).starts_with(&carpetas::normalizar(desinstalador))
    {
        return Some(desinstalador.clone());
    }
    carpetas_vistas.into_iter().next()
}

fn limpiar(valor: Option<&str>) -> Option<String> {
    let valor = valor?.trim().trim_matches('"').trim();
    if valor.is_empty() {
        return None;
    }
    let ruta = claves::expandir(valor);
    carpetas::es_completa(&ruta).then_some(ruta)
}

/// Separa una orden del registro en programa y argumentos ("C:\Program Files\App\uninst.exe /S" sin comillas).
pub fn separar_orden(orden: &str) -> (String, String) {
    let orden = orden.trim();
    if let Some(resto) = orden.strip_prefix('"')
        && let Some(fin) = resto.find('"')
    {
        return (resto[..fin].to_owned(), resto[fin + 1..].trim().to_owned());
    }
    if let Some(posicion) = util::buscar(orden, ".exe") {
        let corte = posicion + 4;
        return (orden[..corte].to_owned(), orden[corte..].trim().to_owned());
    }
    match orden.split_once(' ') {
        Some((exe, args)) => (exe.to_owned(), args.to_owned()),
        None => (orden.to_owned(), String::new()),
    }
}

/// Ejecuta el desinstalador registrado y espera a que termine. Se lanza con el Shell para que pueda pedir permisos
/// (UAC) si los necesita: es el desinstalador del programa, no WinGestor, quien los pide.
pub fn desinstalar(comando: &str) -> Result<(), String> {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, GetLastError};
    use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let (archivo, mut argumentos) = separar(comando);
    if archivo.is_empty() {
        return Err(t!(
            "no tiene orden de desinstalación",
            "it has no uninstall command"
        )
        .to_owned());
    }
    // Algunos MSI registran /I (reparar o modificar) en lugar de /X (desinstalar).
    if archivo.to_lowercase().ends_with("msiexec.exe")
        && argumentos
            .get(..2)
            .is_some_and(|a| a.eq_ignore_ascii_case("/I"))
    {
        argumentos = format!("/X{}", &argumentos[2..]);
    }
    let (archivo, argumentos) = (util::ancho(&archivo), util::ancho(&argumentos));
    // SAFETY: estructura y cadenas propias que viven durante la llamada; el handle del proceso se cierra aquí.
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
        info.lpFile = archivo.as_ptr();
        info.lpParameters = argumentos.as_ptr();
        info.nShow = SW_SHOWNORMAL;
        if ShellExecuteExW(&mut info) == 0 {
            let error = GetLastError();
            return Err(if error == ERROR_CANCELLED {
                crate::catalogo::CANCELADA.to_owned()
            } else {
                std::io::Error::from_raw_os_error(error as i32).to_string()
            });
        }
        if !info.hProcess.is_null() {
            WaitForSingleObject(info.hProcess, INFINITE);
            CloseHandle(info.hProcess);
        }
    }
    Ok(())
}

/// Separa el ejecutable de sus argumentos: `"C:\x\uninst.exe" /S`, `C:\Program Files\x\uninst.exe /S` (rutas con
/// espacios sin comillas) o `MsiExec.exe /X{…}`.
fn separar(comando: &str) -> (String, String) {
    let comando = comando.trim();
    if let Some(resto) = comando.strip_prefix('"')
        && let Some(fin) = resto.find('"')
    {
        return (resto[..fin].to_owned(), resto[fin + 1..].trim().to_owned());
    }
    if let Some(i) = comando.to_lowercase().find(".exe").filter(|&i| i > 0) {
        let corte = i + 4;
        return (
            comando[..corte].to_owned(),
            comando[corte..].trim().to_owned(),
        );
    }
    match comando.split_once(' ') {
        Some((a, b)) => (a.to_owned(), b.to_owned()),
        None => (comando.to_owned(), String::new()),
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn separa_el_desinstalador() {
        assert_eq!(
            separar(r#""C:\Program Files\X\uninst.exe" /S"#),
            (r"C:\Program Files\X\uninst.exe".to_owned(), "/S".to_owned())
        );
        assert_eq!(
            separar(r"C:\Program Files\X\uninst.exe /S"),
            (r"C:\Program Files\X\uninst.exe".to_owned(), "/S".to_owned())
        );
        assert_eq!(
            separar("MsiExec.exe /I{ABC}"),
            ("MsiExec.exe".to_owned(), "/I{ABC}".to_owned())
        );
    }

    #[test]
    fn ordenes() {
        assert_eq!(
            separar_orden(r#""C:\A B\u.exe" /S"#),
            (r"C:\A B\u.exe".into(), "/S".into())
        );
        assert_eq!(
            separar_orden(r"C:\Program Files\App\uninst.exe /S"),
            (r"C:\Program Files\App\uninst.exe".into(), "/S".into())
        );
        assert_eq!(
            separar_orden("MsiExec.exe /X{1}"),
            ("MsiExec.exe".into(), "/X{1}".into())
        );
    }

    #[test]
    fn carga_programas() {
        let p = cargar().unwrap();
        assert!(!p.is_empty());
        assert!(p.iter().all(|p| !p.nombre.is_empty()));
    }
}
