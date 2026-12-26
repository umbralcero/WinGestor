//! Un programa o módulo instalado, venga de la fuente que venga, y lo que se sabe de su actualización.
//!
//! Se envía tal cual (JSON, nombres en PascalCase) a la ventana de WinGestor, que lo muestra.

use serde::{Deserialize, Serialize};

use crate::ignoradas::Ignorada;

/// Fuente que detectó el paquete y que sabe actualizarlo. El orden es también el orden en que se aplican.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum Fuente {
    Winget,
    Registro,
    Store,
    Pip,
    PipVenv,
    Npm,
    PowerShell,
}

impl Fuente {
    pub const TODAS: [Fuente; 7] = [
        Fuente::Winget,
        Fuente::Registro,
        Fuente::Store,
        Fuente::Pip,
        Fuente::PipVenv,
        Fuente::Npm,
        Fuente::PowerShell,
    ];

    /// Nombre fijo: forma parte de las claves que se guardan, no se traduce.
    pub fn nombre(self) -> &'static str {
        match self {
            Fuente::Winget => "winget",
            Fuente::Registro => "Registro",
            Fuente::Store => "Microsoft Store",
            Fuente::Pip => "pip",
            Fuente::PipVenv => "pip (venv)",
            Fuente::Npm => "npm",
            Fuente::PowerShell => "PowerShell",
        }
    }

    /// Nombre que se muestra.
    pub fn rotulo(self) -> &'static str {
        match self {
            Fuente::Registro => t!("Registro", "Registry"),
            _ => self.nombre(),
        }
    }
}

/// Qué riesgo tiene aplicar la actualización disponible.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Seguridad {
    /// Sin conflictos conocidos: entra en "Actualizar todo".
    #[default]
    Segura,
    /// Cambio de versión mayor: puede traer cambios incompatibles con scripts propios.
    Mayor,
    /// Solo puede subir hasta una versión intermedia (`destino`): la última rompería otros paquetes.
    Parcial,
    /// No hay ninguna versión más nueva compatible. No se puede actualizar desde aquí.
    Bloqueada,
}

/// Opinión de la IA sobre una actualización.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Veredicto {
    /// No hay cambios que afecten a cómo se usa: se puede aplicar sola.
    Segura,
    /// Hay cambios que podrían afectar: se propone, no se aplica sola.
    Revisar,
    /// Rompe algo de lo que se usa: mejor no actualizar todavía.
    No,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Paquete {
    pub nombre: String,
    /// Identificador en su fuente (Id de winget, nombre en pip/npm…).
    pub id: Option<String>,
    pub version: Option<String>,
    /// Versión más reciente disponible, o None si está al día o no se sabe.
    pub disponible: Option<String>,
    /// Versión que se instalará al actualizar si no es la disponible (pip puede quedarse en una intermedia).
    pub destino_propio: Option<String>,
    pub editor: Option<String>,
    pub tamano_kb: Option<u64>,
    pub carpeta: Option<String>,
    /// Instalado para todo el equipo (necesita administrador) o solo para el usuario. None si no se sabe.
    pub equipo: Option<bool>,
    pub fuente: Option<Fuente>,
    /// Dato propio de la fuente: comando de desinstalación, PackageFullName, ruta de Python, repositorio…
    pub dato: Option<String>,
    pub desinstalable: bool,
    pub actualizable: bool,
    pub seguridad: Seguridad,
    /// Motivo cuando la actualización no es segura.
    pub nota: Option<String>,
    pub veredicto: Option<Veredicto>,
    pub motivo_ia: Option<String>,
    /// Vulnerabilidades (OSV.dev) de la versión instalada que corrige la actualización.
    pub vulnerabilidades: Vec<String>,
    /// El usuario no quiere esta actualización (o ninguna).
    pub ignorada: Option<Ignorada>,
}

impl Paquete {
    pub fn fuente(&self) -> Fuente {
        self.fuente.unwrap_or(Fuente::Registro)
    }

    /// Versión que se instalará al actualizar.
    pub fn destino(&self) -> Option<&str> {
        self.destino_propio
            .as_deref()
            .or(self.disponible.as_deref())
    }

    pub fn tiene_actualizacion(&self) -> bool {
        self.actualizable && self.disponible.is_some() && self.ignorada.is_none()
    }

    /// Se puede aplicar desde el programa (todo menos las bloqueadas y las ignoradas).
    pub fn aplicable(&self) -> bool {
        self.tiene_actualizacion() && self.seguridad != Seguridad::Bloqueada
    }

    /// Clave del paquete para recordar avisos, pendientes y fallos.
    pub fn clave(&self) -> String {
        format!(
            "{}|{}|{}",
            self.fuente().nombre(),
            self.id.as_deref().unwrap_or(&self.nombre),
            self.editor.as_deref().unwrap_or_default()
        )
    }

    /// Texto de la columna Estado.
    pub fn texto_estado(&self) -> String {
        if !self.tiene_actualizacion() {
            return String::new();
        }
        let escudo = if self.vulnerabilidades.is_empty() {
            ""
        } else {
            "🛡️ "
        };
        let mayor = self.seguridad == Seguridad::Mayor;
        let base = if self.seguridad == Seguridad::Bloqueada {
            t!("⛔ Bloqueada", "⛔ Blocked").to_owned()
        } else {
            match self.veredicto {
                Some(Veredicto::Segura) => if mayor {
                    t!("🤖 Mayor: segura (IA)", "🤖 Major: safe (AI)")
                } else {
                    t!("🤖 Segura (IA)", "🤖 Safe (AI)")
                }
                .to_owned(),
                Some(Veredicto::Revisar) => if mayor {
                    t!("🤖 Mayor: revisar (IA)", "🤖 Major: review (AI)")
                } else {
                    t!("🤖 Revisar (IA)", "🤖 Review (AI)")
                }
                .to_owned(),
                Some(Veredicto::No) => if mayor {
                    t!("🤖 Mayor: no (IA)", "🤖 Major: no (AI)")
                } else {
                    t!("🤖 No (IA)", "🤖 No (AI)")
                }
                .to_owned(),
                None => match self.seguridad {
                    Seguridad::Segura => t!("✅ Segura", "✅ Safe").to_owned(),
                    Seguridad::Mayor => t!("⚠️ Versión mayor", "⚠️ Major version").to_owned(),
                    _ => tf!(
                        "🔶 Hasta {}",
                        "🔶 Up to {}",
                        self.destino().unwrap_or_default()
                    ),
                },
            }
        };
        format!("{escudo}{base}")
    }
}

/// Reglas sobre números de versión.
pub mod version {
    use std::cmp::Ordering;

    /// Primer número de la versión ("v3.2" → 3; "> 3.2", como da winget las aproximadas → 3).
    fn primero(version: Option<&str>) -> Option<u64> {
        let v = version?.trim_start_matches(['<', '>', ' ', 'v', 'V']);
        let digitos: String = v.chars().take_while(char::is_ascii_digit).collect();
        digitos.parse().ok()
    }

    /// True si cambia el primer número de la versión (3.x → 4.x).
    pub fn es_mayor(actual: Option<&str>, disponible: Option<&str>) -> bool {
        matches!((primero(actual), primero(disponible)), (Some(a), Some(d)) if d > a)
    }

    /// Versión mayor de un programa (winget). Los de versiones rápidas (navegadores: 140 → 141 cada mes) o por fecha
    /// (yt-dlp 2026.12, Teams 26304) suben el primer número sin que signifique nada: solo cuenta por debajo de 50.
    pub fn es_mayor_programa(actual: Option<&str>, disponible: Option<&str>) -> bool {
        es_mayor(actual, disponible) && primero(actual).is_some_and(|n| n < 50)
    }

    /// Compara la parte pública de dos versiones numéricas ("2.14.1+cu130" con "2.11.0+cu128").
    pub fn comparar(a: &str, b: &str) -> Ordering {
        fn numeros(v: &str) -> Vec<u64> {
            let nucleo = v.split('+').next().unwrap_or_default();
            let digitos: String = nucleo
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            let mut partes: Vec<u64> = digitos
                .trim_end_matches('.')
                .split('.')
                .map(|p| p.parse().unwrap_or(0))
                .collect();
            while partes.len() > 1 && partes.last() == Some(&0) {
                partes.pop();
            }
            partes
        }
        numeros(a).cmp(&numeros(b))
    }
}

#[cfg(test)]
mod pruebas {
    use std::cmp::Ordering;

    use super::version::*;
    use super::*;

    #[test]
    fn versiones_mayores() {
        assert!(es_mayor(Some("3.2"), Some("4.0")));
        assert!(!es_mayor(Some("3.2"), Some("3.9")));
        assert!(es_mayor(Some("v1.0"), Some("v2.0")));
        assert!(!es_mayor(None, Some("2.0")));
        assert!(es_mayor_programa(Some("24.1"), Some("25.0")));
        assert!(!es_mayor_programa(Some("140.0"), Some("141.0")));
        assert!(!es_mayor_programa(Some("2026.11"), Some("2027.01")));
        // winget antepone «<» o «>» cuando solo conoce la versión aproximada.
        assert!(es_mayor_programa(Some("> 30.1"), Some("31.0")));
        assert!(es_mayor_programa(Some("< 24.9"), Some("26.1")));
        assert!(!es_mayor_programa(Some("> 30.1"), Some("30.2")));
    }

    #[test]
    fn comparar_versiones() {
        assert_eq!(comparar("2.14.1+cu130", "2.11.0+cu128"), Ordering::Greater);
        assert_eq!(comparar("2.11", "2.11.0"), Ordering::Equal);
        assert_eq!(comparar("0.9", "0.10"), Ordering::Less);
    }

    #[test]
    fn estado_y_clave() {
        let mut p = Paquete {
            nombre: "requests".into(),
            id: Some("requests".into()),
            version: Some("2.0".into()),
            disponible: Some("3.0".into()),
            editor: Some("Python 3.13".into()),
            fuente: Some(Fuente::Pip),
            actualizable: true,
            seguridad: Seguridad::Mayor,
            ..Default::default()
        };
        assert_eq!(p.texto_estado(), "⚠️ Versión mayor");
        assert_eq!(p.clave(), "pip|requests|Python 3.13");
        p.vulnerabilidades = vec!["GHSA-1".into()];
        p.veredicto = Some(Veredicto::Segura);
        assert_eq!(p.texto_estado(), "🛡️ 🤖 Mayor: segura (IA)");
        p.seguridad = Seguridad::Parcial;
        p.veredicto = None;
        p.destino_propio = Some("2.5".into());
        assert_eq!(p.texto_estado(), "🛡️ 🔶 Hasta 2.5");
    }
}
