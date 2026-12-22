//! Un mismo programa puede aparecer en el registro (o la Store) y en winget. Se queda la entrada de winget, que sabe
//! actualizar, completada con los datos del registro.

use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;

use crate::modelo::{Fuente, Paquete};

pub fn fusionar(todos: Vec<Paquete>) -> Vec<Paquete> {
    // Índices de los paquetes de winget por nombre (el primero de cada nombre) y por nombre "suelto".
    let mut por_nombre: HashMap<String, usize> = HashMap::new();
    let mut sueltos: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, p) in todos.iter().enumerate() {
        if p.fuente == Some(Fuente::Winget) {
            por_nombre.entry(p.nombre.to_lowercase()).or_insert(i);
            sueltos
                .entry(nombre_suelto(&p.nombre, p.version.as_deref()).to_lowercase())
                .or_default()
                .push(i);
        }
    }
    // El registro a veces añade la versión al nombre ("Standard Notes 3.203.0", "Ollama version 0.40.22"): sin esto
    // no se sabía que es del usuario y se mandaba al servicio de todo el equipo.
    let sueltos: HashMap<String, usize> = sueltos
        .into_iter()
        .filter(|(k, v)| k.chars().count() >= 3 && v.len() == 1)
        .map(|(k, v)| (k, v[0]))
        .collect();

    let mut completar: Vec<(usize, usize)> = Vec::new(); // (winget, registro)
    let mut quitar = vec![false; todos.len()];
    for (i, p) in todos.iter().enumerate() {
        if !matches!(p.fuente, Some(Fuente::Registro | Fuente::Store)) {
            continue;
        }
        let gestor = por_nombre.get(&p.nombre.to_lowercase()).or_else(|| {
            sueltos.get(&nombre_suelto(&p.nombre, p.version.as_deref()).to_lowercase())
        });
        if let Some(&g) = gestor {
            completar.push((g, i));
            quitar[i] = true;
        }
    }

    let mut todos = todos;
    for (g, r) in completar {
        let (editor, tamano, carpeta, equipo) = (
            todos[r].editor.clone(),
            todos[r].tamano_kb,
            todos[r].carpeta.clone(),
            todos[r].equipo,
        );
        let destino = &mut todos[g];
        destino.editor = destino.editor.take().or(editor);
        destino.tamano_kb = destino.tamano_kb.or(tamano);
        destino.carpeta = destino.carpeta.take().or(carpeta);
        destino.equipo = destino.equipo.or(equipo);
    }
    todos
        .into_iter()
        .zip(quitar)
        .filter(|(_, q)| !q)
        .map(|(p, _)| p)
        .collect()
}

/// Nombre sin la versión ni "version", "(x64)"…: "Ollama version 0.40.22" → "Ollama".
pub fn nombre_suelto(nombre: &str, version: Option<&str>) -> String {
    static RUIDO: OnceLock<Regex> = OnceLock::new();
    static ESPACIOS: OnceLock<Regex> = OnceLock::new();
    let ruido = RUIDO.get_or_init(|| {
        Regex::new(r"(?i)\b(version|versión)\b|\((x64|x86|64-bit|32-bit|64 bits|32 bits)\)|\b(x64|x86)\b|\bv?\d+(\.\d+)+\b")
            .unwrap()
    });
    let espacios = ESPACIOS.get_or_init(|| Regex::new(r"[\s\-–]+").unwrap());
    let mut suelto = nombre.to_owned();
    if let Some(v) = version.map(str::trim).filter(|v| !v.is_empty()) {
        suelto = Regex::new(&format!("(?i){}", regex::escape(v)))
            .unwrap()
            .replace_all(&suelto, "")
            .into_owned();
    }
    let suelto = ruido.replace_all(&suelto, "");
    espacios.replace_all(&suelto, " ").trim().to_owned()
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn paquete(nombre: &str, version: &str, fuente: Fuente) -> Paquete {
        Paquete {
            nombre: nombre.into(),
            version: Some(version.into()),
            fuente: Some(fuente),
            ..Default::default()
        }
    }

    #[test]
    fn nombres_sueltos() {
        assert_eq!(
            nombre_suelto("Ollama version 0.40.22", Some("0.40.22")),
            "Ollama"
        );
        assert_eq!(
            nombre_suelto("Standard Notes 3.203.0", Some("3.203.0")),
            "Standard Notes"
        );
        assert_eq!(nombre_suelto("7-Zip 24.08 (x64)", Some("24.08")), "7 Zip");
        assert_eq!(nombre_suelto("Git", None), "Git");
    }

    #[test]
    fn completa_winget_con_el_registro() {
        let mut registro = paquete("Ollama version 0.40.22", "0.40.22", Fuente::Registro);
        registro.equipo = Some(false);
        registro.carpeta = Some(r"C:\Ollama".into());
        let mut git_registro = paquete("Git", "2.40", Fuente::Registro);
        git_registro.equipo = Some(true);
        let otro = paquete("Otro", "1", Fuente::Registro);
        let todos = vec![
            paquete("Ollama", "0.40.22", Fuente::Winget),
            paquete("Git", "2.40", Fuente::Winget),
            registro,
            git_registro,
            otro,
        ];
        let f = fusionar(todos);
        assert_eq!(f.len(), 3);
        assert_eq!(f[0].equipo, Some(false));
        assert_eq!(f[0].carpeta.as_deref(), Some(r"C:\Ollama"));
        assert_eq!(f[1].equipo, Some(true));
        assert_eq!(f[2].nombre, "Otro");
    }
}
