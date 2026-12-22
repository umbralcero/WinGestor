//! `agente-estado.json`: lo que recuerda el agente entre comprobaciones. Lo escribe sobre todo
//! "WinGestor.Motor.exe --comprobar" al terminar (su estado.rs); el agente lo lee para saber cuándo lanzar la
//! siguiente y qué mostrar en el icono. Las horas son segundos desde 1970 (UTC).

use std::path::PathBuf;

use serde_json::{Map, Value};

use crate::util;

#[derive(Default)]
pub struct Estado {
    /// Texto para el icono ("Todo al día", "2 programa(s) abierto(s) esperando…").
    pub texto: Option<String>,
    pub ultima_comprobacion: Option<i64>,
    pub siguiente_comprobacion: Option<i64>,
    pub siguiente_app: Option<i64>,
    /// Versión nueva de WinGestor encontrada en GitHub y aún sin instalar.
    pub app_nueva: Option<String>,
    /// WinGestor se compiló con un repositorio de GitHub del que actualizarse.
    pub hay_repositorio: bool,
}

fn archivo() -> PathBuf {
    util::carpeta_datos().join("agente-estado.json")
}

fn leer_json() -> Map<String, Value> {
    std::fs::read_to_string(archivo())
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| match v {
            Value::Object(mapa) => Some(mapa),
            _ => None,
        })
        .unwrap_or_default()
}

pub fn leer() -> Estado {
    let json = leer_json();
    let texto = |clave: &str| json.get(clave).and_then(Value::as_str).map(str::to_owned);
    let numero = |clave: &str| json.get(clave).and_then(Value::as_i64);
    Estado {
        texto: texto("Estado"),
        ultima_comprobacion: numero("UltimaComprobacion"),
        siguiente_comprobacion: numero("SiguienteComprobacion"),
        siguiente_app: numero("SiguienteApp"),
        app_nueva: texto("AppNueva"),
        hay_repositorio: json.get("HayRepositorio").and_then(Value::as_bool).unwrap_or(false),
    }
}

/// Al cambiar el intervalo desde el menú: la siguiente comprobación pasa a ser la última más el nuevo intervalo
/// (como hacía el agente de siempre). Solo cuando no hay una comprobación en marcha (si la hay, ella lo calcula).
pub fn fijar_siguiente_comprobacion(segundos: i64) {
    let mut json = leer_json();
    json.insert("SiguienteComprobacion".to_owned(), Value::from(segundos));
    let _ = std::fs::create_dir_all(util::carpeta_datos());
    if let Ok(texto) = serde_json::to_string_pretty(&Value::Object(json)) {
        let _ = std::fs::write(archivo(), texto);
    }
}
