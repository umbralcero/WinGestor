//! Carpetas de programas: para saber si un programa está abierto se miran los procesos de su carpeta, así que hay
//! que descartar carpetas compartidas que coincidirían con procesos que no tienen nada que ver.

use std::path::{Path, PathBuf};

use crate::util;

/// Carpetas compartidas por muchos programas (nunca son "la carpeta de un programa").
fn compartidas() -> Vec<PathBuf> {
    let mut carpetas: Vec<PathBuf> = [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "CommonProgramFiles",
        "ProgramData",
        "APPDATA",
        "LOCALAPPDATA",
        "USERPROFILE",
    ]
    .into_iter()
    .filter_map(util::variable)
    .collect();
    if let Some(local) = util::variable("LOCALAPPDATA") {
        carpetas.push(local.join("Programs"));
    }
    carpetas
}

/// Ruta completa en minúsculas terminada en "\", para comparar prefijos sin falsos positivos (App con AppX).
pub fn normalizar(carpeta: &str) -> String {
    let limpia = carpeta.trim().trim_matches('"');
    let completa = std::path::absolute(limpia).unwrap_or_else(|_| PathBuf::from(limpia));
    let mut texto = completa
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase();
    texto.push('\\');
    texto
}

/// True si la ruta es absoluta con letra de unidad o de red ("C:\…", "\\servidor\…").
pub fn es_completa(ruta: &str) -> bool {
    let b = ruta.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
        || ruta.starts_with("\\\\")
}

/// True si la carpeta es propia de un programa. Descarta carpetas compartidas (Program Files, AppData…), Windows
/// (msiexec.exe vive en System32), cachés de instaladores y la raíz de un disco.
pub fn es_propia(carpeta: Option<&str>) -> bool {
    let Some(carpeta) = carpeta
        .map(str::trim)
        .filter(|c| !c.is_empty() && es_completa(c))
    else {
        return false;
    };
    let completa = normalizar(carpeta);
    if let Some(windows) = util::variable("SystemRoot")
        && completa.starts_with(&normalizar(&windows.to_string_lossy()))
    {
        return false;
    }
    if compartidas()
        .iter()
        .any(|c| completa == normalizar(&c.to_string_lossy()))
    {
        return false;
    }
    if completa.contains("\\package cache\\") || completa.contains("\\installer\\") {
        return false;
    }
    Path::new(&completa).parent().is_some() && completa.len() > 3
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn carpetas_de_programas() {
        assert!(es_propia(Some(r"C:\Program Files\Git")));
        assert!(!es_propia(Some(r"C:\Program Files")));
        assert!(!es_propia(Some(r"C:\Program Files\")));
        assert!(!es_propia(Some(r"C:\Windows\System32")));
        assert!(!es_propia(Some(r"C:\")));
        assert!(!es_propia(Some("relativa")));
        assert!(!es_propia(Some(r"C:\ProgramData\Package Cache\{x}")));
        assert!(!es_propia(None));
    }

    #[test]
    fn prefijos_sin_falsos_positivos() {
        assert!(!normalizar(r"C:\AppX\b").starts_with(&normalizar(r"C:\App")));
        assert!(normalizar(r"C:\App\b").starts_with(&normalizar(r"c:\app\")));
    }
}
