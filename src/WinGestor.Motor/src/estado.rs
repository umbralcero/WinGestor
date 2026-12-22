//! `agente-estado.json`: lo que se recuerda entre comprobaciones. Lo escribe la comprobación y lo lee el icono
//! (`src/WinGestor.Agente/src/estado.rs`) para saber cuándo lanzar la siguiente y qué mostrar. Las horas son segundos
//! desde 1970 (UTC). El icono solo cambia `SiguienteComprobacion`, y únicamente cuando no hay una comprobación en marcha.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::util;

/// Avisos que se recuerdan como mucho (los más recientes al final).
const MAX_AVISADOS: usize = 200;

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
#[serde(rename_all = "PascalCase", default)]
pub struct Estado {
    /// Texto del icono ("Todo al día", "2 programa(s) abierto(s) esperando…").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estado: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ultima_comprobacion: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub siguiente_comprobacion: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub siguiente_app: Option<i64>,
    /// Versión nueva de WinGestor encontrada y aún sin instalar (el menú ofrece instalarla).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_nueva: Option<String>,
    /// Hay repositorio de GitHub del que actualizarse (el menú ofrece buscar versión nueva).
    pub hay_repositorio: bool,
    /// Avisos ya mostrados (fallos, versiones mayores…), para no repetirlos cada hora.
    pub avisados: Vec<String>,
}

fn archivo() -> PathBuf {
    util::carpeta_datos().join("agente-estado.json")
}

impl Estado {
    pub fn cargar() -> Self {
        std::fs::read_to_string(archivo())
            .ok()
            .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default()
    }

    /// Se escribe en un archivo aparte y se sustituye: el icono nunca lee uno a medias.
    pub fn guardar(&mut self) {
        if self.avisados.len() > MAX_AVISADOS {
            let sobran = self.avisados.len() - MAX_AVISADOS;
            self.avisados.drain(..sobran);
        }
        let Ok(texto) = serde_json::to_string_pretty(self) else {
            return;
        };
        let _ = std::fs::create_dir_all(util::carpeta_datos());
        let temporal = archivo().with_extension("json.tmp");
        if std::fs::write(&temporal, texto).is_ok() {
            let _ = std::fs::rename(&temporal, archivo());
        }
    }

    /// Anota un aviso. False si ya se había mostrado.
    pub fn anotar_aviso(&mut self, clave: &str) -> bool {
        if self.avisados.iter().any(|a| a == clave) {
            return false;
        }
        self.avisados.push(clave.to_owned());
        true
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn lee_lo_que_escribia_la_app() {
        let e: Estado = serde_json::from_str(
            r#"{"Estado":"Todo al día","UltimaComprobacion":1797800000,"SiguienteComprobacion":1797803600,
                "SiguienteApp":1797886400,"HayRepositorio":false,"Avisados":["revisar|x"]}"#,
        )
        .unwrap();
        assert_eq!(e.estado.as_deref(), Some("Todo al día"));
        assert_eq!(e.siguiente_comprobacion, Some(1797803600));
        assert_eq!(e.avisados, ["revisar|x"]);
        let texto = serde_json::to_string(&e).unwrap();
        assert!(texto.contains("\"Estado\":\"Todo al día\""), "{texto}");
        assert!(!texto.contains("AppNueva"));
    }

    #[test]
    fn avisos_una_sola_vez() {
        let mut e = Estado::default();
        assert!(e.anotar_aviso("a"));
        assert!(!e.anotar_aviso("a"));
    }
}
