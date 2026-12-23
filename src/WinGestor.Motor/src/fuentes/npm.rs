//! Paquetes globales de Node.js (npm install -g).

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::Value;

use crate::modelo::{Fuente, Paquete, Seguridad, version};
use crate::procesos;

/// npm.cmd localiza sus archivos a partir de su propia ruta: hay que lanzarlo con la ruta completa.
pub fn npm() -> Option<PathBuf> {
    procesos::en_path("npm.cmd")
}

pub fn cargar() -> Result<Vec<Paquete>, String> {
    let Some(npm) = npm() else {
        return Ok(Vec::new());
    }; // Node.js no está instalado.
    let lista = procesos::ejecutar(
        &npm,
        &["ls", "-g", "--json", "--depth=0"],
        procesos::CONSULTA,
        None,
    )?;
    if !lista.exito() {
        return Err(lista.resumen_error());
    }
    // "npm outdated" devuelve el código 1 cuando hay algo desactualizado: se mira solo la salida.
    let ultimas = procesos::ejecutar(
        &npm,
        &["outdated", "-g", "--json"],
        procesos::CONSULTA,
        None,
    )
    .map(|s| ultimas_versiones(&s.salida))
    .unwrap_or_default();
    leer(&lista.salida, &ultimas)
}

fn ultimas_versiones(json: &str) -> HashMap<String, String> {
    // Sin red o salida inesperada: se muestra la lista sin información de actualizaciones.
    let Ok(Value::Object(paquetes)) = serde_json::from_str::<Value>(json) else {
        return HashMap::new();
    };
    paquetes
        .into_iter()
        .filter_map(|(nombre, datos)| {
            Some((
                nombre.to_lowercase(),
                datos.get("latest")?.as_str()?.to_owned(),
            ))
        })
        .collect()
}

fn leer(json: &str, ultimas: &HashMap<String, String>) -> Result<Vec<Paquete>, String> {
    let raiz: Value = serde_json::from_str(json).map_err(|e| {
        tf!(
            "respuesta inesperada de npm: {e}",
            "unexpected response from npm: {e}"
        )
    })?;
    let Some(Value::Object(dependencias)) = raiz.get("dependencies") else {
        return Ok(Vec::new());
    };
    Ok(dependencias
        .iter()
        .map(|(nombre, datos)| {
            let version = datos
                .get("version")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let disponible = ultimas.get(&nombre.to_lowercase()).cloned();
            let mayor = version::es_mayor(version.as_deref(), disponible.as_deref());
            Paquete {
                nombre: nombre.clone(),
                id: Some(nombre.clone()),
                version,
                disponible,
                seguridad: if mayor {
                    Seguridad::Mayor
                } else {
                    Seguridad::Segura
                },
                nota: mayor.then(|| {
                    t!(
                        "Cambio de versión mayor: puede tener cambios incompatibles.",
                        "Major version change: it may contain breaking changes."
                    )
                    .to_owned()
                }),
                fuente: Some(Fuente::Npm),
                desinstalable: true,
                actualizable: true,
                ..Default::default()
            }
        })
        .collect())
}

/// Actualiza cada paquete a su versión nueva. Devuelve los fallos ("nombre (motivo)").
pub fn actualizar(paquetes: &[Paquete], progreso: &dyn Fn(&str)) -> Vec<String> {
    let Some(npm) = npm() else {
        return paquetes
            .iter()
            .map(|p| {
                tf!(
                    "{} (no se encontró npm)",
                    "{} (npm was not found)",
                    p.nombre
                )
            })
            .collect();
    };
    let mut fallos = Vec::new();
    for (n, p) in paquetes.iter().enumerate() {
        progreso(&tf!(
            "npm: actualizando {}/{}: {} {} → {}…",
            "npm: updating {}/{}: {} {} → {}…",
            n + 1,
            paquetes.len(),
            p.nombre,
            p.version.as_deref().unwrap_or_default(),
            p.destino().unwrap_or_default()
        ));
        let objetivo = format!(
            "{}@{}",
            p.id.as_deref().unwrap_or(&p.nombre),
            p.disponible.as_deref().unwrap_or("latest")
        );
        match procesos::ejecutar(
            &npm,
            &["install", "-g", &objetivo],
            procesos::INSTALACION,
            None,
        ) {
            Ok(s) if s.exito() => {}
            Ok(s) => fallos.push(format!("{} ({})", p.nombre, s.resumen_error())),
            Err(e) => fallos.push(format!("{} ({e})", p.nombre)),
        }
    }
    fallos
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn lee_la_lista() {
        let ultimas = ultimas_versiones(
            r#"{"typescript":{"current":"5.0.0","wanted":"5.0.0","latest":"6.0.1"}}"#,
        );
        let p = leer(
            r#"{"dependencies":{"typescript":{"version":"5.0.0"},"npm":{"version":"11.0.0"}}}"#,
            &ultimas,
        )
        .unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].disponible.as_deref(), Some("6.0.1"));
        assert_eq!(p[0].seguridad, Seguridad::Mayor);
        assert!(!p[1].tiene_actualizacion());
    }
}
