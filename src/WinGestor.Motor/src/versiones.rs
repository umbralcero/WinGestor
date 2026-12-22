//! Versiones anteriores y retenidas de los programas de winget (los mismos archivos que usa la ventana).
//!
//! - versiones-anteriores.json: la versión que tenía cada programa antes de actualizarlo (30 días). Si después da
//!   problemas, la ventana ofrece «Versión anterior» para volver a ella.
//! - retenidas.json: versiones de las que se ha vuelto atrás. No se aplican solas; se siguen proponiendo y se pueden
//!   instalar a mano. Una versión más nueva sí se aplica con las reglas de siempre.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::modelo::Paquete;
use crate::util;

const DIAS: i64 = 30;

static BLOQUEO: Mutex<()> = Mutex::new(());

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "PascalCase")]
pub struct Anterior {
    pub id: String,
    pub name: String,
    pub previous: String,
    pub updated: String,
    /// Fecha local con su desfase ("2026-12-20T22:15:03+01:00").
    pub date: String,
}

fn ruta_anteriores() -> std::path::PathBuf {
    util::carpeta_datos().join("versiones-anteriores.json")
}

fn ruta_retenidas() -> std::path::PathBuf {
    util::carpeta_datos().join("retenidas.json")
}

fn cargar_anteriores() -> Vec<Anterior> {
    let ahora = util::ahora();
    std::fs::read_to_string(ruta_anteriores())
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<Anterior>>(t.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|a| util::leer_iso(&a.date).is_some_and(|f| ahora - f < DIAS * 86400))
        .collect()
}

fn guardar<T: Serialize>(ruta: std::path::PathBuf, datos: &T) {
    let _ = std::fs::create_dir_all(util::carpeta_datos());
    if let Ok(texto) = serde_json::to_string(datos) {
        let _ = std::fs::write(ruta, texto);
    }
}

/// Anota la versión de la que se sube, para poder volver a ella.
pub fn anotar(p: &Paquete) {
    let (Some(id), Some(antes), Some(despues)) =
        (p.id.as_deref(), p.version.as_deref(), p.destino())
    else {
        return;
    };
    if antes == despues {
        return;
    }
    let Ok(_bloqueo) = BLOQUEO.lock() else { return };
    let mut todas: Vec<Anterior> = cargar_anteriores()
        .into_iter()
        .filter(|a| !util::igual(&a.id, id))
        .collect();
    todas.push(Anterior {
        id: id.to_owned(),
        name: p.nombre.clone(),
        previous: antes.to_owned(),
        updated: despues.to_owned(),
        date: util::iso_local(util::ahora()),
    });
    guardar(ruta_anteriores(), &todas);
}

/// La versión anterior del programa, si se actualizó hace poco y sigue en la versión a la que se subió.
pub fn anterior(p: &Paquete) -> Option<Anterior> {
    let id = p.id.as_deref()?;
    let _bloqueo = BLOQUEO.lock().ok()?;
    cargar_anteriores()
        .into_iter()
        .find(|a| util::igual(&a.id, id) && Some(a.updated.as_str()) == p.version.as_deref())
}

pub fn olvidar(id: &str) {
    let Ok(_bloqueo) = BLOQUEO.lock() else { return };
    let todas: Vec<Anterior> = cargar_anteriores()
        .into_iter()
        .filter(|a| !util::igual(&a.id, id))
        .collect();
    guardar(ruta_anteriores(), &todas);
}

fn cargar_retenidas() -> HashMap<String, String> {
    std::fs::read_to_string(ruta_retenidas())
        .ok()
        .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default()
}

/// Retiene una versión (se ha vuelto atrás desde ella).
pub fn retener(id: &str, version: &str) {
    let Ok(_bloqueo) = BLOQUEO.lock() else { return };
    let mut todas = cargar_retenidas();
    todas.retain(|k, _| !util::igual(k, id));
    todas.insert(id.to_owned(), version.to_owned());
    guardar(ruta_retenidas(), &todas);
}

/// True si la actualización lleva a una versión retenida.
pub fn retenida(p: &Paquete) -> bool {
    let (Some(id), Some(destino)) = (p.id.as_deref(), p.destino()) else {
        return false;
    };
    let Ok(_bloqueo) = BLOQUEO.lock() else {
        return false;
    };
    cargar_retenidas()
        .iter()
        .any(|(k, v)| util::igual(k, id) && v == destino)
}
