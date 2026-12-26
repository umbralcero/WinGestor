//! La lista de programas de un equipo en un archivo, para instalarlos en otro. Es el formato de `winget export`: también
//! sirve con `winget import`, y aquí se abren las que crea winget. Guarda qué programas hay, no sus versiones.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};

use crate::ayudante::id_valido;
use crate::fuentes::winget::Encontrado;
use crate::modelo::{Fuente, Paquete};
use crate::util;

const MAXIMO_BYTES: u64 = 5 * 1024 * 1024;
const MAXIMO_PROGRAMAS: usize = 2000;

/// Los repositorios de winget, como los describe `winget export`.
fn repositorio(nombre: &str) -> Value {
    match nombre {
        "winget" => json!({
            "Argument": "https://cdn.winget.microsoft.com/cache",
            "Identifier": "Microsoft.Winget.Source_8wekyb3d8bbwe",
            "Name": "winget",
            "Type": "Microsoft.PreIndexed.Package"
        }),
        _ => json!({
            "Argument": "https://storeedgefd.dsx.mp.microsoft.com/v9.0",
            "Identifier": "StoreEdgeFD",
            "Name": "msstore",
            "Type": "Microsoft.Rest"
        }),
    }
}

/// El texto del archivo y cuántos programas lleva.
fn componer(paquetes: &[Paquete], fecha: &str) -> (String, usize) {
    let mut fuentes = Vec::new();
    let mut total = 0;
    for origen in ["winget", "msstore"] {
        let suyos: BTreeMap<String, Value> = paquetes
            .iter()
            .filter(|p| p.fuente() == Fuente::Winget && p.dato.as_deref() == Some(origen))
            .filter_map(|p| {
                let id = p.id.as_deref().filter(|id| id_valido(id))?;
                Some((
                    id.to_lowercase(),
                    json!({"PackageIdentifier": id, "Name": p.nombre}),
                ))
            })
            .collect();
        if !suyos.is_empty() {
            total += suyos.len();
            fuentes.push(json!({
                "Packages": suyos.into_values().collect::<Vec<_>>(),
                "SourceDetails": repositorio(origen),
            }));
        }
    }
    let datos = json!({
        "$schema": "https://aka.ms/winget-packages.schema.2.0.json",
        "CreationDate": fecha,
        "Sources": fuentes,
    });
    (
        serde_json::to_string_pretty(&datos).unwrap_or_default(),
        total,
    )
}

pub fn guardar(ruta: &Path, paquetes: &[Paquete]) -> Result<usize, String> {
    let (texto, total) = componer(paquetes, &util::iso_local(util::ahora()));
    if total == 0 {
        return Err(t!(
            "no hay ningún programa de winget que guardar",
            "there are no winget programs to save"
        )
        .to_owned());
    }
    std::fs::write(ruta, texto).map_err(|e| e.to_string())?;
    Ok(total)
}

/// Los programas de la lista y cuántos se dejan fuera (de otros repositorios o con un identificador no válido).
fn interpretar(texto: &str) -> Result<(Vec<Encontrado>, usize), String> {
    let ajeno = || {
        t!(
            "no es una lista de programas de WinGestor ni de winget",
            "it is not a program list from WinGestor or winget"
        )
        .to_owned()
    };
    let datos: Value =
        serde_json::from_str(texto.trim_start_matches('\u{feff}')).map_err(|_| ajeno())?;
    let mut programas: BTreeMap<(String, String), Encontrado> = BTreeMap::new();
    let mut fuera = 0;
    for fuente in datos["Sources"].as_array().ok_or_else(ajeno)? {
        let origen = fuente["SourceDetails"]["Name"].as_str().unwrap_or_default();
        for p in fuente["Packages"].as_array().into_iter().flatten() {
            let id = p["PackageIdentifier"].as_str().unwrap_or_default();
            if !matches!(origen, "winget" | "msstore") || !id_valido(id) {
                fuera += 1;
                continue;
            }
            // El nombre lo escribe quien haya hecho el archivo: solo sirve para mostrarlo.
            let nombre: String = p["Name"]
                .as_str()
                .unwrap_or(id)
                .chars()
                .filter(|c| !c.is_control())
                .take(100)
                .collect();
            programas.insert(
                (origen.to_owned(), id.to_lowercase()),
                Encontrado {
                    name: nombre,
                    id: id.to_owned(),
                    version: None,
                    source: origen.to_owned(),
                },
            );
        }
    }
    if programas.len() > MAXIMO_PROGRAMAS {
        return Err(t!(
            "la lista tiene demasiados programas",
            "the list has too many programs"
        )
        .to_owned());
    }
    Ok((programas.into_values().collect(), fuera))
}

pub fn leer(ruta: &Path) -> Result<(Vec<Encontrado>, usize), String> {
    let tamano = std::fs::metadata(ruta).map_err(|e| e.to_string())?.len();
    if tamano > MAXIMO_BYTES {
        return Err(t!("el archivo es demasiado grande", "the file is too large").to_owned());
    }
    let bytes = std::fs::read(ruta).map_err(|e| e.to_string())?;
    interpretar(&String::from_utf8_lossy(&bytes))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn paquete(nombre: &str, id: &str, fuente: Fuente, dato: &str) -> Paquete {
        Paquete {
            nombre: nombre.into(),
            id: Some(id.into()),
            version: Some("1".into()),
            fuente: Some(fuente),
            dato: Some(dato.into()),
            ..Default::default()
        }
    }

    #[test]
    fn se_lee_lo_que_se_guarda() {
        let (texto, total) = componer(
            &[
                paquete("VLC", "VideoLAN.VLC", Fuente::Winget, "winget"),
                paquete("7-Zip", "7zip.7zip", Fuente::Winget, "winget"),
                paquete("7-Zip (x64)", "7zip.7zip", Fuente::Winget, "winget"),
                paquete("Foto", "9NBLGGH4NNS1", Fuente::Winget, "msstore"),
                paquete("raro", "--nada", Fuente::Winget, "winget"),
                paquete("requests", "requests", Fuente::Pip, "python.exe"),
            ],
            "2026-12-26T10:00:00+01:00",
        );
        assert_eq!(total, 3);
        let (programas, fuera) = interpretar(&texto).unwrap();
        let ids: Vec<&str> = programas.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["9NBLGGH4NNS1", "7zip.7zip", "VideoLAN.VLC"]);
        assert_eq!((programas[2].name.as_str(), fuera), ("VLC", 0));
    }

    #[test]
    fn listas_de_winget_y_ajenas() {
        let (p, fuera) = interpretar(
            "\u{feff}{\"Sources\":[{\"Packages\":[{\"PackageIdentifier\":\"Git.Git\",\"Version\":\"2\"},\
             {\"PackageIdentifier\":\"a b; c\"}],\"SourceDetails\":{\"Name\":\"winget\"}},\
             {\"Packages\":[{\"PackageIdentifier\":\"X.Y\"}],\"SourceDetails\":{\"Name\":\"empresa\"}}]}",
        )
        .unwrap();
        assert_eq!((p.len(), p[0].name.as_str(), fuera), (1, "Git.Git", 2));
        assert!(interpretar("{}").is_err());
        assert!(interpretar("hola").is_err());
    }
}
