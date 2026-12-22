//! Protocolo entre WinGestor (ventana y agente, sin privilegios) y el servicio (SYSTEM), por la tubería
//! [`NOMBRE_TUBERIA`]: una petición JSON por línea y una respuesta JSON por línea, con los nombres de propiedad
//! en PascalCase. La aplicación tiene el mismo protocolo en `src/WinGestor.Motor/src/servicio.rs`: cualquier
//! cambio aquí ha de hacerse también allí.
//!
//! ```text
//! {"Accion":"version"}                           → {"Ok":true,"Error":null,"Version":"1.3.0"}
//! {"Accion":"actualizar","Id":"Editor.Programa"} → {"Ok":false,"Error":"…","Version":null}
//! ```

use serde::{Deserialize, Serialize};

pub const NOMBRE_TUBERIA: &str = r"\\.\pipe\WinGestor.Servicio";

pub const ACCION_VERSION: &str = "version";
pub const ACCION_ACTUALIZAR: &str = "actualizar";

/// Respuesta cuando SYSTEM no ve el programa: suele estar instalado solo para el usuario (en su perfil).
/// WinGestor lo actualiza entonces como el usuario, sin permisos. La aplicación compara este texto.
pub const ERROR_NO_INSTALADO: &str = "el servicio solo actualiza programas que ya están instalados";

pub const ERROR_PETICION: &str = "petición no válida";

/// "version" o "actualizar" (con `id`).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Peticion {
    pub accion: Option<String>,
    pub id: Option<String>,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct Respuesta {
    pub ok: bool,
    pub error: Option<String>,
    pub version: Option<String>,
}

impl Respuesta {
    pub fn bien() -> Self {
        Self { ok: true, error: None, version: None }
    }

    pub fn version(version: &str) -> Self {
        Self { ok: true, error: None, version: Some(version.to_owned()) }
    }

    pub fn fallo(error: impl Into<String>) -> Self {
        Self { ok: false, error: Some(error.into()), version: None }
    }
}

/// Ids de winget: "Editor.Programa", con puntos, guiones, "+" y "_" (máximo 128 caracteres ASCII).
pub fn id_valido(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 128
        && bytes[0].is_ascii_alphanumeric()
        && bytes.iter().all(|c| c.is_ascii_alphanumeric() || b".+_-".contains(c))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn ids() {
        assert!(id_valido("Mozilla.Firefox"));
        assert!(id_valido("Notepad++.Notepad++"));
        assert!(id_valido("7zip.7zip"));
        assert!(id_valido("Python.Python.3_13-x"));
        assert!(!id_valido(""));
        assert!(!id_valido(".Mozilla"));
        assert!(!id_valido("Mozilla Firefox"));
        assert!(!id_valido("a\"; calc"));
        assert!(!id_valido("Mozilla.Firefox\n"));
        assert!(!id_valido("Ñandú.App"));
        assert!(!id_valido(&"a".repeat(129)));
        assert!(id_valido(&"a".repeat(128)));
    }

    #[test]
    fn json_como_la_aplicacion() {
        // System.Text.Json sin opciones: PascalCase y los null se escriben.
        let p: Peticion = serde_json::from_str(r#"{"Accion":"actualizar","Id":"Mozilla.Firefox"}"#).unwrap();
        assert_eq!(p.accion.as_deref(), Some("actualizar"));
        assert_eq!(p.id.as_deref(), Some("Mozilla.Firefox"));
        let p: Peticion = serde_json::from_str(r#"{"Accion":"version","Id":null}"#).unwrap();
        assert_eq!(p.accion.as_deref(), Some("version"));
        assert!(p.id.is_none());
        assert!(serde_json::from_str::<Peticion>("null").is_err());
        assert_eq!(
            serde_json::to_string(&Respuesta::version("1.3.0")).unwrap(),
            r#"{"Ok":true,"Error":null,"Version":"1.3.0"}"#
        );
        assert_eq!(
            serde_json::to_string(&Respuesta::fallo("x")).unwrap(),
            r#"{"Ok":false,"Error":"x","Version":null}"#
        );
    }
}
