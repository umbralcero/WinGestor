//! settings.json (el mismo archivo que usan el icono y la ventana): solo se lee. Lo cambian el menú del icono y la
//! ventana.

use serde::Deserialize;

use crate::modelo::{Paquete, Seguridad, Veredicto};
use crate::{util, versiones};

/// Qué actualizaciones se aplican sin preguntar.
#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Nivel {
    /// Solo las ✅.
    SafeOnly,
    /// ✅ y 🔶; las de versión mayor se avisan para revisarlas.
    #[default]
    AllButMajor,
    /// Todo lo aplicable, como "Actualizar todo".
    Everything,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Proveedor {
    #[default]
    None,
    ClaudeCode,
    Anthropic,
    OpenAiCompatible,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "PascalCase", default)]
pub struct Ia {
    pub provider: Proveedor,
    pub model: String,
    pub program_model: Option<String>,
    pub daily_limit: u32,
    pub endpoint: String,
    pub auto_apply_if_safe: bool,
    pub include_project_code: bool,
    pub review_all: bool,
    pub deep_review: bool,
    pub script_folders: Vec<String>,
    /// En la comprobación: false si esta vez la IA no ha respondido (no se guarda).
    #[serde(skip)]
    pub responde: bool,
}

impl Default for Ia {
    fn default() -> Self {
        Self {
            provider: Proveedor::None,
            model: String::new(),
            program_model: None,
            daily_limit: 60,
            endpoint: "http://localhost:11434/v1".to_owned(),
            auto_apply_if_safe: true,
            include_project_code: true,
            review_all: true,
            deep_review: true,
            script_folders: Vec::new(),
            responde: true,
        }
    }
}

impl Ia {
    /// Modelo por defecto de cada proveedor (Claude Code: el que tenga configurado).
    pub fn modelo_por_defecto(proveedor: Proveedor) -> &'static str {
        match proveedor {
            Proveedor::Anthropic => "claude-opus-5-5",
            Proveedor::OpenAiCompatible => "qwen3:8b",
            _ => "",
        }
    }

    /// Modelo de las bibliotecas (se contrastan con tu código).
    pub fn modelo(&self) -> String {
        match self.model.trim() {
            "" => Self::modelo_por_defecto(self.provider).to_owned(),
            modelo => modelo.to_owned(),
        }
    }

    /// Modelo de los programas, que solo resumen notas sin leer código (por defecto, uno más barato).
    pub fn modelo_programas(&self) -> String {
        match self.program_model.as_deref().map(str::trim) {
            None => match self.provider {
                Proveedor::ClaudeCode => "sonnet".to_owned(),
                Proveedor::Anthropic => "claude-sonnet-5-5".to_owned(),
                _ => self.modelo(),
            },
            Some("") => self.modelo(),
            Some(modelo) => modelo.to_owned(),
        }
    }

    /// Investigación a fondo disponible con esta configuración (solo con Claude Code).
    pub fn a_fondo(&self) -> bool {
        self.deep_review && self.provider == Proveedor::ClaudeCode
    }

    /// La IA decide qué se aplica (está configurada, revisa todo y responde).
    pub fn decide(&self) -> bool {
        self.provider != Proveedor::None && self.review_all && self.responde
    }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "PascalCase", default)]
pub struct Ajustes {
    pub auto_apply: Nivel,
    pub interval_minutes: u32,
    pub paused: bool,
    pub auto_update_app: bool,
    /// Consultar en OSV.dev las vulnerabilidades de los módulos de pip y npm.
    pub check_vulnerabilities: bool,
    pub ai: Ia,
    /// "es", "en" o, si no se ha elegido, el de Windows.
    pub language: Option<String>,
}

impl Default for Ajustes {
    fn default() -> Self {
        Self {
            auto_apply: Nivel::AllButMajor,
            interval_minutes: 60,
            paused: false,
            auto_update_app: true,
            check_vulnerabilities: true,
            ai: Ia::default(),
            language: None,
        }
    }
}

impl Ajustes {
    pub fn cargar() -> Self {
        std::fs::read_to_string(util::carpeta_datos().join("settings.json"))
            .ok()
            .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default()
    }

    /// ¿Se aplica sola esta actualización?
    pub fn aplicar_sola(&self, p: &Paquete) -> bool {
        // Si la IA dice que rompe algo, nunca sola; tampoco una versión de la que se volvió atrás.
        if !p.aplicable() || p.veredicto == Some(Veredicto::No) || versiones::retenida(p) {
            return false;
        }
        // La IA revisa todo: se aplica solo lo que ella da por seguro; lo que aún no ha revisado espera a la
        // siguiente comprobación. Si la IA no responde, las reglas de siempre.
        if self.ai.decide() {
            return self.aprobada_por_ia(p);
        }
        let por_reglas = match self.auto_apply {
            Nivel::SafeOnly => p.seguridad == Seguridad::Segura,
            Nivel::AllButMajor => matches!(p.seguridad, Seguridad::Segura | Seguridad::Parcial),
            Nivel::Everything => true,
        };
        por_reglas || self.aprobada_por_ia(p)
    }

    /// La IA la ha revisado y la considera segura. Las versiones mayores, solo si se ha elegido aplicarlas solas.
    pub fn aprobada_por_ia(&self, p: &Paquete) -> bool {
        self.ai.provider != Proveedor::None
            && p.veredicto == Some(Veredicto::Segura)
            && (p.seguridad != Seguridad::Mayor || self.ai.auto_apply_if_safe)
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use crate::modelo::Fuente;

    fn paquete(seguridad: Seguridad) -> Paquete {
        Paquete {
            nombre: "x".into(),
            id: Some("x-prueba-ajustes".into()),
            version: Some("1".into()),
            disponible: Some("2".into()),
            fuente: Some(Fuente::Npm),
            actualizable: true,
            seguridad,
            ..Default::default()
        }
    }

    #[test]
    fn lee_settings_de_la_app() {
        let a: Ajustes = serde_json::from_str(
            r#"{"AutoApply":"SafeOnly","IntervalMinutes":360,"Paused":false,"StartWithWindows":true,"FirstRunDone":true,
                "AutoUpdateApp":true,"Ai":{"Provider":"ClaudeCode","Model":"opus","ProgramModel":null,"DailyLimit":60,
                "Endpoint":"x","AutoApplyIfSafe":true,"IncludeProjectCode":true,"ReviewAll":true,"DeepReview":true,
                "ScriptFolders":[]}}"#,
        )
        .unwrap();
        assert_eq!(a.auto_apply, Nivel::SafeOnly);
        assert_eq!(a.interval_minutes, 360);
        assert_eq!(a.ai.provider, Proveedor::ClaudeCode);
        assert!(a.ai.decide());
        assert!(a.check_vulnerabilities, "sin el campo, activado");
        let a: Ajustes = serde_json::from_str(r#"{"CheckVulnerabilities":false}"#).unwrap();
        assert!(!a.check_vulnerabilities);
        assert!(a.language.is_none());
        let a: Ajustes = serde_json::from_str(r#"{"Language":null}"#).unwrap();
        assert!(a.language.is_none());
        let a: Ajustes = serde_json::from_str(r#"{"Language":"en"}"#).unwrap();
        assert_eq!(a.language.as_deref(), Some("en"));
    }

    #[test]
    fn reglas_sin_ia() {
        let a = Ajustes::default();
        assert!(a.aplicar_sola(&paquete(Seguridad::Segura)));
        assert!(a.aplicar_sola(&paquete(Seguridad::Parcial)));
        assert!(!a.aplicar_sola(&paquete(Seguridad::Mayor)));
        assert!(!a.aplicar_sola(&paquete(Seguridad::Bloqueada)));
    }

    #[test]
    fn la_ia_decide() {
        let mut a = Ajustes::default();
        a.ai.provider = Proveedor::ClaudeCode;
        let mut p = paquete(Seguridad::Segura);
        assert!(!a.aplicar_sola(&p), "sin revisar: espera");
        p.veredicto = Some(Veredicto::Segura);
        assert!(a.aplicar_sola(&p));
        p.veredicto = Some(Veredicto::No);
        assert!(!a.aplicar_sola(&p));
        a.ai.responde = false;
        p.veredicto = None;
        assert!(
            a.aplicar_sola(&p),
            "si la IA no responde, las reglas de siempre"
        );
    }
}
