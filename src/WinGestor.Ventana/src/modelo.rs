//! Los paquetes tal como los manda el motor y lo que se muestra de ellos.

use serde::Deserialize;

/// Las del filtro, en el orden en que se ven; la primera, sin filtrar.
pub fn fuentes() -> [&'static str; 8] {
    [
        todas(),
        "winget",
        t!("Registro", "Registry"),
        "Microsoft Store",
        "pip",
        "pip (venv)",
        "npm",
        "PowerShell",
    ]
}

pub fn todas() -> &'static str {
    t!("Todas las fuentes", "All sources")
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Paquete {
    pub nombre: String,
    pub id: Option<String>,
    pub version: Option<String>,
    pub disponible: Option<String>,
    pub destino_propio: Option<String>,
    pub editor: Option<String>,
    pub tamano_kb: Option<u64>,
    pub fuente: String,
    pub desinstalable: bool,
    pub actualizable: bool,
    pub seguridad: Option<String>,
    pub nota: Option<String>,
    pub veredicto: Option<String>,
    pub motivo_ia: Option<String>,
    pub vulnerabilidades: Vec<String>,
    /// "Version" (solo la que hay) o "Siempre".
    pub ignorada: Option<String>,
    pub anterior: Option<Anterior>,
    /// Instalado para todo el equipo (`None`: no se sabe).
    pub equipo: Option<bool>,
    pub dato: Option<String>,
    /// Posición en la última lista del motor: así se le nombran los paquetes.
    #[serde(skip)]
    pub indice: usize,
}

/// La versión que tenía antes de que WinGestor lo actualizara.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Anterior {
    pub version: String,
    pub fecha: String,
}

impl Paquete {
    pub fn hay_actualizacion(&self) -> bool {
        self.actualizable && self.disponible.is_some() && self.ignorada.is_none()
    }

    /// Se puede decir que no se quieren sus actualizaciones (el registro y la Store solo se listan).
    pub fn ignorable(&self) -> bool {
        !matches!(self.fuente.as_str(), "Registro" | "Store")
    }

    fn bloqueada(&self) -> bool {
        self.seguridad.as_deref() == Some("Bloqueada")
    }

    /// La versión a la que se actualiza (la última compatible).
    pub fn destino(&self) -> &str {
        self.destino_propio
            .as_deref()
            .or(self.disponible.as_deref())
            .unwrap_or_default()
    }

    pub fn es_programa(&self) -> bool {
        matches!(self.fuente.as_str(), "Winget" | "Registro")
    }

    pub fn mayor(&self) -> bool {
        self.seguridad.as_deref() == Some("Mayor")
    }

    pub fn parcial(&self) -> bool {
        self.seguridad.as_deref() == Some("Parcial")
    }

    pub fn aplicable(&self) -> bool {
        self.hay_actualizacion() && !self.bloqueada()
    }

    pub fn nombre_fuente(&self) -> &'static str {
        match self.fuente.as_str() {
            "Winget" => "winget",
            "Store" => "Microsoft Store",
            "Pip" => "pip",
            "PipVenv" => "pip (venv)",
            "Npm" => "npm",
            "PowerShell" => "PowerShell",
            _ => t!("Registro", "Registry"),
        }
    }

    pub fn estado(&self) -> String {
        if self.ignorada.is_some() {
            let escudo = if self.vulnerabilidades.is_empty() { "" } else { "🛡️ " };
            return format!("{escudo}{}", t!("🔕 Ignorada", "🔕 Ignored"));
        }
        if !self.hay_actualizacion() {
            return String::new();
        }
        let mayor = self.mayor();
        let texto = if self.bloqueada() {
            t!("⛔ Bloqueada", "⛔ Blocked").to_owned()
        } else {
            match (self.veredicto.as_deref(), mayor) {
                (Some("Segura"), true) => t!("🤖 Mayor: segura (IA)", "🤖 Major: safe (AI)").to_owned(),
                (Some("Segura"), false) => t!("🤖 Segura (IA)", "🤖 Safe (AI)").to_owned(),
                (Some("Revisar"), true) => t!("🤖 Mayor: revisar (IA)", "🤖 Major: review (AI)").to_owned(),
                (Some("Revisar"), false) => t!("🤖 Revisar (IA)", "🤖 Review (AI)").to_owned(),
                (Some("No"), true) => t!("🤖 Mayor: no (IA)", "🤖 Major: no (AI)").to_owned(),
                (Some("No"), false) => t!("🤖 No (IA)", "🤖 No (AI)").to_owned(),
                (_, true) => t!("⚠️ Versión mayor", "⚠️ Major version").to_owned(),
                _ if self.parcial() => tf!("🔶 Hasta {}", "🔶 Up to {}", self.destino()),
                _ => t!("✅ Segura", "✅ Safe").to_owned(),
            }
        };
        if self.vulnerabilidades.is_empty() {
            texto
        } else {
            format!("🛡️ {texto}")
        }
    }

    /// Lo que se explica al pasar el ratón por la columna Estado.
    pub fn explicacion(&self) -> Option<String> {
        let mut partes = Vec::new();
        partes.extend(self.ignorada.as_deref().map(|i| {
            if i == "Siempre" {
                t!("🔕 Ignoras todas sus actualizaciones.", "🔕 You ignore all its updates.").to_owned()
            } else {
                tf!(
                    "🔕 Ignoras la versión {}. Cuando salga otra, se volverá a proponer.",
                    "🔕 You ignore version {}. When a newer one comes out, it will be suggested again.",
                    self.destino()
                )
            }
        }));
        if !self.vulnerabilidades.is_empty() {
            partes.push(tf!(
                "🛡️ Corrige vulnerabilidades: {}", "🛡️ Fixes vulnerabilities: {}",
                self.vulnerabilidades.join(", ")
            ));
        }
        partes.extend(self.nota.clone().filter(|n| !n.trim().is_empty()));
        partes.extend(self.motivo_ia.as_ref().map(|m| tf!("IA: {m}", "AI: {m}")));
        (!partes.is_empty()).then(|| partes.join("\n\n"))
    }

    pub fn tamano(&self) -> String {
        let decimales = |v: f64, n: usize| {
            let t = format!("{v:.n$}");
            crate::idioma::decimales(t.trim_end_matches('0').trim_end_matches('.').to_owned())
        };
        match self.tamano_kb {
            None | Some(0) => String::new(),
            Some(kb) if kb < 1024 => format!("{kb} KB"),
            Some(kb) if kb < 1024 * 1024 => format!("{} MB", decimales(kb as f64 / 1024.0, 1)),
            Some(kb) => format!("{} GB", decimales(kb as f64 / 1_048_576.0, 2)),
        }
    }

    /// Texto de una columna de la tabla.
    pub fn celda(&self, columna: usize) -> String {
        match columna {
            0 => self.nombre.clone(),
            1 => self.version.clone().unwrap_or_default(),
            2 => self.disponible.clone().unwrap_or_default(),
            3 => self.estado(),
            4 => self.editor.clone().unwrap_or_default(),
            5 => self.tamano(),
            _ => self.nombre_fuente().to_owned(),
        }
    }

    /// Orden de gravedad; sin actualización, al principio.
    fn gravedad(&self) -> u8 {
        match self.seguridad.as_deref() {
            Some("Mayor") => 1,
            Some("Parcial") => 2,
            Some("Bloqueada") => 3,
            _ => 0,
        }
    }

    pub fn coincide(&self, texto: &str, fuente: &str, solo_actualizables: bool) -> bool {
        if solo_actualizables && !self.hay_actualizacion() {
            return false;
        }
        if fuente != todas() && self.nombre_fuente() != fuente {
            return false;
        }
        let texto = texto.trim().to_lowercase();
        texto.is_empty()
            || [
                Some(self.nombre.as_str()),
                self.id.as_deref(),
                self.editor.as_deref(),
            ]
            .into_iter()
            .flatten()
            .any(|t| t.to_lowercase().contains(&texto))
    }
}

/// Un programa encontrado en winget.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Encontrado {
    pub name: String,
    pub id: String,
    pub version: Option<String>,
    pub source: Option<String>,
    #[serde(skip)]
    pub instalado: Option<String>,
}

impl Encontrado {
    pub fn celda(&self, columna: usize) -> String {
        match columna {
            0 => self.name.clone(),
            1 => self.id.clone(),
            2 => self.version.clone().unwrap_or_default(),
            3 => self.instalado.clone().unwrap_or_default(),
            _ => self.source.clone().unwrap_or_default(),
        }
    }
}

/// Para ordenar como espera una persona: sin distinguir mayúsculas ni acentos.
fn clave(texto: &str) -> String {
    texto
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' => 'a',
            'é' | 'è' | 'ë' => 'e',
            'í' | 'ì' | 'ï' => 'i',
            'ó' | 'ò' | 'ö' => 'o',
            'ú' | 'ù' | 'ü' => 'u',
            c => c,
        })
        .collect()
}

/// Los paquetes que se ven, por su posición en `lista`, filtrados y ordenados por `columna`.
pub fn visibles(
    lista: &[Paquete],
    texto: &str,
    fuente: &str,
    solo: bool,
    columna: usize,
    al_reves: bool,
) -> Vec<usize> {
    let mut v: Vec<usize> = (0..lista.len())
        .filter(|i| lista[*i].coincide(texto, fuente, solo))
        .collect();
    match columna {
        3 => v.sort_by_key(|i| {
            let p = &lista[*i];
            (p.hay_actualizacion(), p.ignorada.is_some(), p.gravedad())
        }),
        5 => v.sort_by_key(|i| lista[*i].tamano_kb),
        c => v.sort_by_cached_key(|i| clave(&lista[*i].celda(c))),
    }
    if al_reves {
        v.reverse();
    }
    v
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn lista() -> Vec<Paquete> {
        serde_json::from_str(
            r#"[
            {"Nombre":"zlib","Version":"1","Fuente":"Pip","TamanoKb":2048,"Actualizable":true,"Disponible":"2","Seguridad":"Segura","Veredicto":null},
            {"Nombre":"Árbol","Id":"Foo.Arbol","Fuente":"Winget","TamanoKb":1610612,"Actualizable":true,"Disponible":"3","Seguridad":"Mayor","Veredicto":"Revisar","MotivoIa":"porque sí","Vulnerabilidades":["CVE-1"]},
            {"Nombre":"bloqueado","Fuente":"Npm","Actualizable":true,"Disponible":"9","Seguridad":"Bloqueada","Nota":"lo fija otro"},
            {"Nombre":"Cosa","Editor":"Foo SL","Fuente":"Registro","CampoNuevo":1}
        ]"#,
        )
        .unwrap()
    }

    /// Los campos que lee la ventana existen en lo que manda el motor.
    #[test]
    fn mismos_campos_que_el_motor() {
        let motor = [
            include_str!("../../WinGestor.Motor/src/modelo.rs"),
            include_str!("../../WinGestor.Motor/src/ventana.rs"),
        ]
        .concat();
        let mio = include_str!("modelo.rs");
        let campos: Vec<&str> = mio
            .split("pub struct Paquete {")
            .nth(1)
            .and_then(|r| r.split("\n}").next())
            .unwrap()
            .lines()
            .filter_map(|l| l.trim().strip_prefix("pub ")?.split(':').next())
            .filter(|c| *c != "indice")
            .collect();
        assert!(campos.len() > 10);
        for c in campos {
            assert!(motor.contains(&format!(" {c}:")), "el motor no manda «{c}»");
        }
    }

    #[test]
    fn textos_de_cada_paquete() {
        let l = lista();
        assert_eq!(l[0].estado(), "✅ Segura");
        assert_eq!(l[1].estado(), "🛡️ 🤖 Mayor: revisar (IA)");
        assert_eq!(l[2].estado(), "⛔ Bloqueada");
        assert_eq!(l[3].estado(), "");
        assert_eq!(l[0].tamano(), "2 MB");
        assert_eq!(l[1].tamano(), "1,54 GB");
        assert!(!l[2].aplicable() && l[2].hay_actualizacion());
        assert_eq!(
            l[1].explicacion().unwrap(),
            "🛡️ Corrige vulnerabilidades: CVE-1\n\nIA: porque sí"
        );
    }

    #[test]
    fn lo_ignorado_se_ve_pero_no_cuenta() {
        let mut l = lista();
        l[1].ignorada = Some("Version".into());
        assert_eq!(l[1].estado(), "🛡️ 🔕 Ignorada");
        assert!(l[1].explicacion().unwrap().starts_with("🔕 Ignoras la versión 3."));
        assert!(!l[1].hay_actualizacion() && !l[1].aplicable());
        assert_eq!(visibles(&l, "", todas(), true, 0, false), [2, 0]);
        l[3].ignorada = Some("Siempre".into());
        assert_eq!(l[3].estado(), "🔕 Ignorada");
        assert!(!l[3].ignorable() && l[1].ignorable());
    }

    #[test]
    fn filtra_y_ordena() {
        let l = lista();
        assert_eq!(visibles(&l, "", todas(), false, 0, false), [1, 2, 3, 0]);
        assert_eq!(visibles(&l, "", todas(), false, 0, true), [0, 3, 2, 1]);
        assert_eq!(visibles(&l, " foo ", todas(), false, 0, false), [1, 3]);
        assert_eq!(visibles(&l, "", "pip", false, 0, false), [0]);
        assert_eq!(visibles(&l, "", todas(), true, 3, true), [2, 1, 0]);
        assert_eq!(visibles(&l, "", todas(), false, 5, true)[0], 1);
    }
}
