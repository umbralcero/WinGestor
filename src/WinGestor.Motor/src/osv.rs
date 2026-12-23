//! Avisos de seguridad de OSV.dev (base de datos abierta y gratuita: PyPI, npm…). Una actualización que corrige
//! vulnerabilidades de la versión instalada se marca 🛡️, se revisa antes y la IA lo tiene en cuenta. Solo se envían
//! nombres y versiones de paquetes, nunca rutas ni nada más del equipo. Se puede desactivar (`CheckVulnerabilities`).

use serde_json::{Value, json};

use crate::http;
use crate::modelo::{Fuente, Paquete};

fn ecosistema(p: &Paquete) -> Option<&'static str> {
    match p.fuente() {
        Fuente::Pip | Fuente::PipVenv => Some("PyPI"),
        Fuente::Npm => Some("npm"),
        _ => None,
    }
}

/// Marca en cada paquete con actualización las vulnerabilidades que corrige. Sin red, no hace nada.
pub fn marcar(paquetes: &mut [Paquete]) {
    let indices: Vec<usize> = paquetes
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            p.tiene_actualizacion()
                && ecosistema(p).is_some()
                && p.version.is_some()
                && p.destino().is_some()
        })
        .map(|(i, _)| i)
        .collect();
    if indices.is_empty() {
        return;
    }
    // Una consulta con la versión instalada y otra con la nueva: se corrige lo que está en la primera y no en la
    // segunda.
    let consulta = |nueva: bool| -> Vec<Value> {
        indices
            .iter()
            .map(|&i| {
                let p = &paquetes[i];
                let version = if nueva { p.destino() } else { p.version.as_deref() };
                json!({"package": {"name": p.id.as_deref().unwrap_or(&p.nombre), "ecosystem": ecosistema(p)}, "version": version})
            })
            .collect()
    };
    // Sin conexión o servicio caído: se sigue sin esta información.
    let (Ok(ahora), Ok(despues)) = (consultar(consulta(false)), consultar(consulta(true))) else {
        return;
    };
    for ((i, mut antes), despues) in indices.into_iter().zip(ahora).zip(despues) {
        antes.retain(|v| !despues.contains(v));
        antes.sort();
        paquetes[i].vulnerabilidades = antes;
    }
}

/// Ids de las vulnerabilidades de cada consulta (OSV admite 1000 por petición).
fn consultar(consultas: Vec<Value>) -> Result<Vec<Vec<String>>, String> {
    let mut todas = Vec::with_capacity(consultas.len());
    for bloque in consultas.chunks(1000) {
        let respuesta: Value = http::cliente()
            .post("https://api.osv.dev/v1/querybatch")
            .send_json(json!({ "queries": bloque }))
            .map_err(|e| e.to_string())?
            .body_mut()
            .read_json()
            .map_err(|e| e.to_string())?;
        let resultados = respuesta["results"]
            .as_array()
            .ok_or(t!("respuesta vacía de OSV", "empty response from OSV"))?;
        if resultados.len() != bloque.len() {
            return Err(t!(
                "respuesta incompleta de OSV",
                "incomplete response from OSV"
            )
            .to_owned());
        }
        todas.extend(resultados.iter().map(|r| {
            r["vulns"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v["id"].as_str().map(str::to_owned))
                .collect()
        }));
    }
    Ok(todas)
}
