//! Actualizaciones que el usuario no quiere: ignoradas.json guarda, por paquete, la versión que se salta o «*» si no
//! quiere ninguna. Lo ignorado sigue en la lista, pero ni se propone ni se aplica, tampoco desde el agente.

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::modelo::{Fuente, Paquete};
use crate::util;

const TODAS: &str = "*";

static BLOQUEO: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Ignorada {
    /// Solo la versión que hay ahora: la siguiente se vuelve a proponer.
    Version,
    /// Ninguna versión, hasta que se diga lo contrario.
    Siempre,
}

type Lista = BTreeMap<String, String>;

/// Un módulo de pip se ignora en su entorno, no en todos. En las demás fuentes el editor no cuenta: puede cambiar de
/// una versión a otra.
fn clave(p: &Paquete) -> String {
    let id = p.id.as_deref().unwrap_or(&p.nombre);
    match p.fuente() {
        Fuente::Pip | Fuente::PipVenv => format!(
            "{}|{id}|{}",
            p.fuente().nombre(),
            p.editor.as_deref().unwrap_or_default()
        ),
        otra => format!("{}|{id}", otra.nombre()),
    }
    .to_lowercase()
}

fn estado(lista: &Lista, p: &Paquete) -> Option<Ignorada> {
    let version = lista.get(&clave(p))?;
    if version == TODAS {
        Some(Ignorada::Siempre)
    } else {
        (p.disponible.is_some() && p.destino() == Some(version)).then_some(Ignorada::Version)
    }
}

/// Apunta el cambio (`None`: se deja de ignorar). Una versión solo se puede saltar si hay una actualización.
fn anotar(lista: &mut Lista, p: &Paquete, como: Option<Ignorada>) {
    let version = match como {
        Some(Ignorada::Siempre) => Some(TODAS),
        Some(Ignorada::Version) => p.disponible.as_ref().and(p.destino()),
        None => None,
    };
    match version {
        Some(v) => lista.insert(clave(p), v.to_owned()),
        None => lista.remove(&clave(p)),
    };
}

fn ruta() -> std::path::PathBuf {
    util::carpeta_datos().join("ignoradas.json")
}

fn cargar() -> Lista {
    std::fs::read_to_string(ruta())
        .ok()
        .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default()
}

/// Marca los paquetes ignorados.
pub fn marcar(paquetes: &mut [Paquete]) {
    let lista = cargar();
    for p in paquetes {
        p.ignorada = estado(&lista, p);
    }
}

pub fn es_ignorada(p: &Paquete) -> bool {
    estado(&cargar(), p).is_some()
}

/// Cambia lo que se ignora de estos paquetes y los deja marcados.
pub fn cambiar(paquetes: &mut [&mut Paquete], como: Option<Ignorada>) -> Result<(), String> {
    let _bloqueo = BLOQUEO.lock().unwrap_or_else(|e| e.into_inner());
    let mut lista = cargar();
    for p in paquetes.iter() {
        anotar(&mut lista, p, como);
    }
    // El agente puede estar leyéndolo: se escribe aparte y se sustituye de una vez.
    let texto = serde_json::to_string_pretty(&lista).map_err(|e| e.to_string())?;
    let nuevo = ruta().with_extension("nuevo");
    std::fs::create_dir_all(util::carpeta_datos())
        .and_then(|()| std::fs::write(&nuevo, texto))
        .and_then(|()| std::fs::rename(&nuevo, ruta()))
        .map_err(|e| {
            tf!(
                "no se pudo guardar lo que se ignora: {e}",
                "could not save what is ignored: {e}"
            )
        })?;
    for p in paquetes.iter_mut() {
        p.ignorada = estado(&lista, p);
    }
    Ok(())
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn paquete(fuente: Fuente, editor: &str, disponible: Option<&str>) -> Paquete {
        Paquete {
            nombre: "Uno".into(),
            id: Some("Foo.Uno".into()),
            version: Some("1.0".into()),
            disponible: disponible.map(Into::into),
            editor: Some(editor.into()),
            fuente: Some(fuente),
            actualizable: true,
            ..Default::default()
        }
    }

    #[test]
    fn una_version_caduca_con_la_siguiente() {
        let mut lista = Lista::new();
        let mut p = paquete(Fuente::Winget, "Foo SL", Some("1.1"));
        anotar(&mut lista, &p, Some(Ignorada::Version));
        assert_eq!(estado(&lista, &p), Some(Ignorada::Version));
        p.editor = Some("Foo SL (1.1)".into());
        assert_eq!(estado(&lista, &p), Some(Ignorada::Version));
        p.disponible = Some("1.2".into());
        assert_eq!(estado(&lista, &p), None);
        p.disponible = None;
        assert_eq!(estado(&lista, &p), None);
    }

    #[test]
    fn siempre_hasta_que_se_quite() {
        let mut lista = Lista::new();
        let mut p = paquete(Fuente::Winget, "", None);
        anotar(&mut lista, &p, Some(Ignorada::Version));
        assert!(lista.is_empty(), "sin actualización no hay versión que saltar");
        anotar(&mut lista, &p, Some(Ignorada::Siempre));
        p.disponible = Some("9".into());
        assert_eq!(estado(&lista, &p), Some(Ignorada::Siempre));
        p.ignorada = estado(&lista, &p);
        assert!(!p.tiene_actualizacion() && !p.aplicable());
        anotar(&mut lista, &p, None);
        assert_eq!(estado(&lista, &p), None);
    }

    #[test]
    fn pip_por_entorno() {
        let mut lista = Lista::new();
        anotar(
            &mut lista,
            &paquete(Fuente::PipVenv, "web", Some("2")),
            Some(Ignorada::Siempre),
        );
        assert!(estado(&lista, &paquete(Fuente::PipVenv, "web", None)).is_some());
        assert!(estado(&lista, &paquete(Fuente::PipVenv, "otro", None)).is_none());
    }
}
