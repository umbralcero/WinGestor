//! Paquetes con versión "local" (torch 2.11.0+cu128) vienen de los índices de PyTorch, uno por variante de CUDA.
//! PyPI solo tiene la variante sin GPU, así que hay que actualizarlos desde su índice, y para llegar a la última
//! versión a veces hay que saltar a una variante de CUDA más nueva (cu128 → cu130).

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use regex::Regex;

use crate::procesos;
use crate::{http, util};

const BASE: &str = "https://download.pytorch.org/whl/";

pub fn indice(variante: &str) -> String {
    format!("{BASE}{variante}")
}

/// "2.11.0+cu128" → "cu128"; None si la versión no tiene parte local.
pub fn variante_de(version: &str) -> Option<&str> {
    version.split_once('+').map(|(_, v)| v)
}

/// Variantes en las que buscar versiones nuevas: la actual y las de CUDA más nuevas que admita el driver. "cpu" se
/// queda en "cpu". Variantes desconocidas (rocm, builds propias…) no se tocan.
pub fn candidatas(actual: &str, cuda_driver: Option<u32>) -> Vec<String> {
    if actual == "cpu" {
        return vec!["cpu".to_owned()];
    }
    let Some(codigo) = actual
        .strip_prefix("cu")
        .and_then(|c| c.parse::<u32>().ok())
    else {
        return Vec::new();
    };
    let maximo = codigo.max(cuda_driver.unwrap_or(codigo));
    (codigo..=maximo).map(|c| format!("cu{c}")).collect()
}

/// Máxima versión de CUDA que admite el driver de NVIDIA, codificada como en los índices (13.4 → 134), o None si
/// no hay GPU NVIDIA. Se consulta una vez.
pub fn cuda_driver() -> Option<u32> {
    static CUDA: OnceLock<Option<u32>> = OnceLock::new();
    *CUDA.get_or_init(|| {
        let salida =
            procesos::probar("nvidia-smi.exe", &[] as &[&str]).filter(procesos::Salida::exito)?;
        leer_cuda(&salida.salida)
    })
}

fn leer_cuda(texto: &str) -> Option<u32> {
    // Drivers antiguos: "CUDA Version: 12.8"; recientes: "CUDA UMD Version: 13.4".
    let c = Regex::new(r"CUDA (?:UMD )?Version:\s*(\d+)\.(\d+)")
        .unwrap()
        .captures(texto)?;
    Some(c[1].parse::<u32>().ok()? * 10 + c[2].parse::<u32>().ok()?)
}

/// Última versión de un paquete en una variante, compatible con ese Python (None si no hay).
pub fn ultima(python: &Path, paquete: &str, variante: &str) -> Option<String> {
    let salida = procesos::ejecutar(
        python,
        &[
            "-m",
            "pip",
            "index",
            "versions",
            paquete,
            "--index-url",
            &indice(variante),
            "--disable-pip-version-check",
        ],
        procesos::CONSULTA,
        None,
    )
    .ok()
    .filter(procesos::Salida::exito)?;
    // Primera línea: "torch (2.14.1+cu130)"
    let c = Regex::new(r"(?m)^\S+ \(([^)]+)\)")
        .unwrap()
        .captures(&salida.salida)?;
    Some(c[1].trim().to_owned())
}

/// Índice local (file://) con solo las páginas de `paquetes` de una variante, enlazando a los archivos reales de
/// download.pytorch.org.
///
/// Con --extra-index-url apuntando al índice completo de PyTorch, pip lo consulta para CADA módulo del entorno
/// (numpy, pillow… también están ahí) y el plan pasa de ~2 s a ~20 s. Con este mini-índice solo encuentra torch,
/// torchvision… y para leer sus dependencias descarga únicamente el .metadata (PEP 658). Se rehace cada 10 minutos
/// para ver versiones recién publicadas.
pub fn mini_indice(variante: &str, paquetes: &[String]) -> Result<String, String> {
    static HECHOS: OnceLock<Mutex<HashMap<String, (Instant, String)>>> = OnceLock::new();
    let mut nombres: Vec<String> = paquetes.iter().map(|p| p.to_lowercase()).collect();
    nombres.sort();
    nombres.dedup();
    let clave = format!("{variante}|{}", nombres.join(","));
    let hechos = HECHOS.get_or_init(Mutex::default);
    if let Some((cuando, url)) = hechos.lock().ok().and_then(|h| h.get(&clave).cloned())
        && cuando.elapsed() < Duration::from_secs(600)
    {
        return Ok(url);
    }

    let resumen = &util::sha256(&nombres.join(","))[..12];
    let raiz = util::carpeta_datos()
        .join("pytorch-index")
        .join(format!("{variante}-{resumen}"));
    let enlace = Regex::new(r#"href="([^"]+)""#).unwrap();
    for paquete in &nombres {
        let pagina = format!("{BASE}{variante}/{paquete}/");
        let html = http::texto(&pagina)?;
        let html = enlace.replace_all(&html, |c: &regex::Captures| {
            format!("href=\"{}\"", absoluta(&pagina, &c[1]))
        });
        let carpeta = raiz.join(paquete);
        std::fs::create_dir_all(&carpeta).map_err(|e| e.to_string())?;
        let temporal = carpeta.join(format!("index.{}.tmp", util::aleatorio()));
        std::fs::write(&temporal, html.as_bytes()).map_err(|e| e.to_string())?;
        std::fs::rename(&temporal, carpeta.join("index.html")).map_err(|e| e.to_string())?;
    }
    let url = format!(
        "file:///{}/",
        raiz.to_string_lossy()
            .replace('\\', "/")
            .replace(' ', "%20")
    );
    if let Ok(mut h) = hechos.lock() {
        h.insert(clave, (Instant::now(), url.clone()));
    }
    Ok(url)
}

/// Une un enlace relativo de la página de un índice con la dirección de la página.
fn absoluta(pagina: &str, enlace: &str) -> String {
    if enlace.contains("://") {
        return enlace.to_owned();
    }
    let servidor = pagina.splitn(4, '/').take(3).collect::<Vec<_>>().join("/"); // "https://download.pytorch.org"
    if enlace.starts_with('/') {
        return format!("{servidor}{enlace}");
    }
    let mut partes: Vec<&str> = pagina.trim_end_matches('/').split('/').collect();
    for parte in enlace.split('/') {
        match parte {
            ".." => {
                if partes.len() > 3 {
                    partes.pop();
                }
            }
            "." => {}
            otra => partes.push(otra),
        }
    }
    partes.join("/")
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn variantes() {
        assert_eq!(variante_de("2.11.0+cu128"), Some("cu128"));
        assert_eq!(candidatas("cu128", Some(130)), ["cu128", "cu129", "cu130"]);
        assert_eq!(candidatas("cu128", None), ["cu128"]);
        assert_eq!(candidatas("cpu", Some(130)), ["cpu"]);
        assert!(candidatas("rocm6.2", Some(130)).is_empty());
    }

    #[test]
    fn cuda_del_driver() {
        assert_eq!(
            leer_cuda("| NVIDIA-SMI 580  Driver Version: 580  CUDA Version: 12.8 |"),
            Some(128)
        );
        assert_eq!(leer_cuda("CUDA UMD Version: 13.4"), Some(134));
        assert_eq!(leer_cuda("nada"), None);
    }

    #[test]
    fn enlaces_absolutos() {
        let p = "https://download.pytorch.org/whl/cu130/torch/";
        assert_eq!(
            absoluta(p, "/whl/cu130/torch-2.9.whl#sha256=1"),
            "https://download.pytorch.org/whl/cu130/torch-2.9.whl#sha256=1"
        );
        assert_eq!(
            absoluta(p, "../../torch-2.9.whl"),
            "https://download.pytorch.org/whl/torch-2.9.whl"
        );
        assert_eq!(absoluta(p, "https://x/y"), "https://x/y");
    }
}
