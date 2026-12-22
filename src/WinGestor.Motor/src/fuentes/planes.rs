//! Guarda en disco los planes de pip ya calculados (pip-planes.json).
//! La clave incluye las versiones instaladas y las disponibles de todo el entorno: si algo cambia la clave es otra
//! y el plan se recalcula; si no, se reutiliza y la carga se ahorra la resolución de pip.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::util;

const MAXIMO: usize = 30;

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "PascalCase")]
struct Entrada {
    /// Segundos desde 1970.
    guardado: i64,
    plan: HashMap<String, String>,
}

static BLOQUEO: Mutex<()> = Mutex::new(());

fn ruta() -> std::path::PathBuf {
    util::carpeta_datos().join("pip-planes.json")
}

fn cargar() -> HashMap<String, Entrada> {
    std::fs::read_to_string(ruta())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn clave(partes: &[String]) -> String {
    util::sha256(&partes.join("\n"))
}

pub fn leer(clave: &str) -> Option<HashMap<String, String>> {
    let _bloqueo = BLOQUEO.lock().ok()?;
    cargar().remove(clave).map(|e| e.plan)
}

pub fn guardar(clave: &str, plan: &HashMap<String, String>) {
    let Ok(_bloqueo) = BLOQUEO.lock() else { return };
    let mut entradas = cargar();
    entradas.insert(
        clave.to_owned(),
        Entrada {
            guardado: util::ahora(),
            plan: plan.clone(),
        },
    );
    if entradas.len() > MAXIMO {
        let mut fechas: Vec<(i64, String)> = entradas
            .iter()
            .map(|(k, e)| (e.guardado, k.clone()))
            .collect();
        fechas.sort();
        for (_, k) in fechas.into_iter().take(entradas.len() - MAXIMO) {
            entradas.remove(&k);
        }
    }
    let _ = std::fs::create_dir_all(util::carpeta_datos());
    if let Ok(texto) = serde_json::to_string(&entradas) {
        // Sin caché la próxima carga simplemente recalcula el plan.
        let _ = std::fs::write(ruta(), texto);
    }
}
