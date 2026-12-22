//! Intérpretes de Python cuyos módulos se gestionan con pip: los globales y los entornos virtuales (venv) de las
//! carpetas de proyectos.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

use crate::procesos;
use crate::util;

/// Un intérprete de Python. `etiqueta` es lo que se muestra en la columna Editor ("Python 3.13",
/// "venv MiProyecto\.venv").
#[derive(Clone, Debug)]
pub struct Entorno {
    pub etiqueta: String,
    pub python: PathBuf,
}

/// Intérpretes globales según el lanzador "py". Si no está, el python.exe del PATH, evitando el alias de
/// WindowsApps (que abre Microsoft Store en lugar de ejecutar Python).
pub fn globales() -> Vec<Entorno> {
    static LINEA: OnceLock<Regex> = OnceLock::new();
    // Ejemplo de línea: " -V:3.13 *        C:\Users\...\Python313\python.exe"
    let linea =
        LINEA.get_or_init(|| Regex::new(r"(?i)^\s*-V:(\S+)\s+\*?\s*(.+\.exe)\s*$").unwrap());
    if let Some(salida) = procesos::probar("py.exe", &["-0p"]).filter(procesos::Salida::exito) {
        let encontrados: Vec<Entorno> = salida
            .salida
            .lines()
            .filter_map(|l| linea.captures(l))
            .map(|c| (c[1].to_owned(), PathBuf::from(c[2].trim())))
            .filter(|(_, ruta)| ruta.is_file())
            .map(|(version, python)| Entorno {
                etiqueta: format!("Python {version}"),
                python,
            })
            .collect();
        if !encontrados.is_empty() {
            return encontrados;
        }
    }
    std::env::var("PATH")
        .unwrap_or_default()
        .split(';')
        .filter(|d| !d.is_empty() && util::buscar(d, "\\WindowsApps").is_none())
        .map(|d| Path::new(d.trim()).join("python.exe"))
        .find(|p| p.is_file())
        .map(|python| {
            vec![Entorno {
                etiqueta: "Python".to_owned(),
                python,
            }]
        })
        .unwrap_or_default()
}

const PROFUNDIDAD: usize = 4;
const SALTAR: [&str; 10] = [
    "node_modules",
    ".git",
    "bin",
    "obj",
    "__pycache__",
    "site-packages",
    "dist",
    "build",
    ".idea",
    ".vs",
];

/// Carpetas donde se suelen guardar proyectos: las habituales del perfil de usuario y "Proyectos", "Projects",
/// "repos", "src" o "dev" en la raíz de cada disco fijo.
pub fn carpetas_de_proyectos() -> Vec<PathBuf> {
    let mut carpetas: Vec<PathBuf> = Vec::new();
    if let Some(perfil) = util::variable("USERPROFILE") {
        for sub in [
            r"source\repos",
            "Projects",
            "Proyectos",
            r"Documents\GitHub",
        ] {
            carpetas.push(perfil.join(sub));
        }
    }
    for disco in discos_fijos() {
        for nombre in ["Proyectos", "Projects", "repos", "src", "dev"] {
            carpetas.push(PathBuf::from(format!("{disco}:\\{nombre}")));
        }
    }
    let mut unicas: Vec<PathBuf> = Vec::new();
    for c in carpetas.into_iter().filter(|c| c.is_dir()) {
        if !unicas
            .iter()
            .any(|u| util::igual(&u.to_string_lossy(), &c.to_string_lossy()))
        {
            unicas.push(c);
        }
    }
    unicas
}

fn discos_fijos() -> Vec<char> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    const DRIVE_FIXED: u32 = 3;
    // SAFETY: funciones sin parámetros de salida.
    let mascara = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mascara & (1 << i) != 0)
        .map(|i| (b'A' + i) as char)
        .filter(|letra| unsafe { GetDriveTypeW(util::ancho(format!("{letra}:\\")).as_ptr()) } == DRIVE_FIXED)
        .collect()
}

/// Entornos virtuales (carpetas con pyvenv.cfg) dentro de las carpetas de proyectos.
pub fn venvs(raices: &[PathBuf]) -> Vec<Entorno> {
    let mut encontrados = Vec::new();
    for raiz in raices {
        buscar(raiz, raiz, 0, &mut encontrados);
    }
    encontrados
}

fn buscar(raiz: &Path, carpeta: &Path, profundidad: usize, encontrados: &mut Vec<Entorno>) {
    let python = carpeta.join("Scripts").join("python.exe");
    if carpeta.join("pyvenv.cfg").is_file() && python.is_file() {
        let relativa = carpeta
            .strip_prefix(raiz)
            .unwrap_or(carpeta)
            .to_string_lossy()
            .into_owned();
        encontrados.push(Entorno {
            etiqueta: format!("venv {}", if relativa.is_empty() { "." } else { &relativa }),
            python,
        });
        return; // No se buscan entornos dentro de otro entorno.
    }
    if profundidad >= PROFUNDIDAD {
        return;
    }
    let Ok(hijas) = std::fs::read_dir(carpeta) else {
        return;
    };
    let mut hijas: Vec<PathBuf> = hijas
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()))
        .filter(|e| !es_enlace(&e.path()))
        .filter(|e| {
            !SALTAR
                .iter()
                .any(|s| util::igual(s, &e.file_name().to_string_lossy()))
        })
        .map(|e| e.path())
        .collect();
    hijas.sort();
    for hija in hijas {
        buscar(raiz, &hija, profundidad + 1, encontrados);
    }
}

/// Puntos de unión y enlaces (no se siguen: podrían dar vueltas o salir de la carpeta).
fn es_enlace(ruta: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    std::fs::symlink_metadata(ruta)
        .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn encuentra_venvs() {
        let raiz = std::env::temp_dir().join(format!("wg-prueba-{}", util::aleatorio()));
        let venv = raiz.join("proyecto").join(".venv");
        std::fs::create_dir_all(venv.join("Scripts")).unwrap();
        std::fs::write(venv.join("pyvenv.cfg"), "").unwrap();
        std::fs::write(venv.join("Scripts").join("python.exe"), "").unwrap();
        std::fs::create_dir_all(raiz.join("node_modules").join("x")).unwrap();
        let encontrados = venvs(std::slice::from_ref(&raiz));
        std::fs::remove_dir_all(&raiz).unwrap();
        assert_eq!(encontrados.len(), 1);
        assert_eq!(encontrados[0].etiqueta, r"venv proyecto\.venv");
    }
}
