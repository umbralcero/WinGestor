//! Lo que la ventana guarda o consulta fuera del motor: `settings.json` (se conserva lo que no se toca), las claves de
//! API cifradas, el consumo de la IA y si el agente arranca con Windows. Los mismos archivos y formatos que el motor.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use windows::Win32::Foundation::{CloseHandle, HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData};
use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows::core::w;
use windows_sys::Win32::System::Registry::HKEY_CURRENT_USER;

use crate::{ajustes, idioma, util};

pub const DIRECCION: &str = "http://localhost:11434/v1";

/// Los proveedores de IA, en el orden del desplegable, con el nombre que llevan en `settings.json`.
pub const PROVEEDORES: [&str; 4] = ["None", "ClaudeCode", "Anthropic", "OpenAiCompatible"];
pub const SIN_IA: usize = 0;
pub const CLAUDE_CODE: usize = 1;
pub const ANTHROPIC: usize = 2;
pub const COMPATIBLE: usize = 3;

/// La parte de la IA de `settings.json` que se cambia en su ventana.
#[derive(Clone, Debug, PartialEq)]
pub struct Ia {
    pub proveedor: usize,
    pub modelo: String,
    /// `None`: automático.
    pub modelo_programas: Option<String>,
    pub limite: u32,
    pub direccion: String,
    pub aplicar_si_segura: bool,
    pub ver_codigo: bool,
    pub todas: bool,
    pub a_fondo: bool,
}

impl Ia {
    pub fn leer() -> Self {
        Self::desde(ajustes::leer_json().get("Ai").unwrap_or(&Value::Null))
    }

    fn desde(v: &Value) -> Self {
        let texto = |clave: &str| v[clave].as_str().map(str::to_owned);
        let si = |clave: &str| v[clave].as_bool().unwrap_or(true);
        Self {
            proveedor: PROVEEDORES
                .iter()
                .position(|p| v["Provider"] == **p)
                .unwrap_or(SIN_IA),
            modelo: texto("Model").unwrap_or_default(),
            modelo_programas: texto("ProgramModel"),
            limite: v["DailyLimit"].as_u64().map_or(60, |n| n as u32),
            direccion: texto("Endpoint").unwrap_or_else(|| DIRECCION.into()),
            aplicar_si_segura: si("AutoApplyIfSafe"),
            ver_codigo: si("IncludeProjectCode"),
            todas: si("ReviewAll"),
            a_fondo: si("DeepReview"),
        }
    }

    /// Los campos sobre los que ya hubiera (así no se pierde ninguno que esta ventana no conozca).
    fn sobre(&self, antes: Option<&Value>) -> Value {
        let mut m = antes.and_then(Value::as_object).cloned().unwrap_or_default();
        let nuevos = json!({
            "Provider": PROVEEDORES[self.proveedor],
            "Model": self.modelo,
            "ProgramModel": self.modelo_programas,
            "DailyLimit": self.limite,
            "Endpoint": self.direccion,
            "AutoApplyIfSafe": self.aplicar_si_segura,
            "IncludeProjectCode": self.ver_codigo,
            "ReviewAll": self.todas,
            "DeepReview": self.a_fondo,
        });
        m.extend(nuevos.as_object().cloned().unwrap_or_default());
        Value::Object(m)
    }

    pub fn json(&self) -> Value {
        self.sobre(ajustes::leer_json().get("Ai"))
    }

    pub fn guardar(&self) {
        ajustes::cambiar("Ai", self.json());
    }

    pub fn modelo_por_defecto(proveedor: usize) -> &'static str {
        match proveedor {
            ANTHROPIC => "claude-opus-5-5",
            COMPATIBLE => "qwen3:8b",
            _ => "", // Claude Code: el modelo que tenga configurado.
        }
    }

    pub fn modelo_efectivo(&self) -> String {
        match self.modelo.trim() {
            "" => Self::modelo_por_defecto(self.proveedor).into(),
            m => m.into(),
        }
    }

    pub fn modelo_programas_efectivo(&self) -> String {
        match self.modelo_programas.as_deref().map(str::trim) {
            None => match self.proveedor {
                CLAUDE_CODE => "sonnet".into(),
                ANTHROPIC => "claude-sonnet-5-5".into(),
                _ => self.modelo_efectivo(),
            },
            Some("") => self.modelo_efectivo(),
            Some(m) => m.into(),
        }
    }
}

// ───────────────────────────── Claves de API ─────────────────────────────

fn archivo_clave(proveedor: usize) -> PathBuf {
    util::carpeta_datos().join(format!("clave-{}.bin", PROVEEDORES[proveedor].to_lowercase()))
}

pub fn hay_clave(proveedor: usize) -> bool {
    archivo_clave(proveedor).is_file()
}

/// Guarda la clave cifrada con DPAPI para el usuario de Windows (la lee `ia/proveedores.rs` del motor). Nunca se escribe
/// en settings.json ni en el registro.
pub fn guardar_clave(proveedor: usize, clave: &str) -> Result<(), String> {
    let cifrada = cifrar(clave.trim().as_bytes()).ok_or(t!(
        "no se pudo cifrar la clave",
        "could not encrypt the key"
    ))?;
    let _ = std::fs::create_dir_all(util::carpeta_datos());
    std::fs::write(archivo_clave(proveedor), cifrada).map_err(|e| tf!(
        "no se pudo guardar la clave: {e}",
        "could not save the key: {e}"
    ))
}

fn cifrar(datos: &[u8]) -> Option<Vec<u8>> {
    let bloque = |d: &[u8]| CRYPT_INTEGER_BLOB {
        cbData: d.len() as u32,
        pbData: d.as_ptr().cast_mut(),
    };
    let mut salida = CRYPT_INTEGER_BLOB::default();
    // SAFETY: bloques propios con su tamaño (la función no los modifica); la salida se copia y se libera aquí.
    unsafe {
        CryptProtectData(
            &bloque(datos),
            None,
            Some(&bloque(b"WinGestor.Ai.v1")),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut salida,
        )
        .ok()?;
        let copia = std::slice::from_raw_parts(salida.pbData, salida.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(salida.pbData.cast())));
        Some(copia)
    }
}

// ───────────────────────────── Consumo de la IA ─────────────────────────────

/// Resumen de `ia-uso.jsonl`: hoy, 7 días y 30 días.
pub fn consumo() -> String {
    let texto = std::fs::read_to_string(util::carpeta_datos().join("ia-uso.jsonl")).unwrap_or_default();
    resumir_consumo(&texto, util::inicio_del_dia())
}

fn resumir_consumo(texto: &str, hoy: i64) -> String {
    let apuntes: Vec<(i64, i64, f64)> = texto
        .lines()
        .filter_map(|l| {
            let v: Value = serde_json::from_str(l).ok()?;
            let tokens = ["InputTokens", "OutputTokens", "CacheTokens"]
                .iter()
                .filter_map(|c| v[c].as_i64())
                .sum();
            Some((
                util::leer_iso(v["Date"].as_str()?)?,
                tokens,
                v["CostUsd"].as_f64().unwrap_or_default(),
            ))
        })
        .collect();
    let linea = |nombre: &str, dias: i64| {
        let desde = hoy - dias * 86400;
        let dentro: Vec<_> = apuntes.iter().filter(|a| a.0 >= desde).collect();
        if dentro.is_empty() {
            return tf!("{nombre}: nada", "{nombre}: none");
        }
        let coste: f64 = dentro.iter().map(|a| a.2).sum();
        format!(
            "{nombre}: {} {}, {} tokens{}",
            dentro.len(),
            if dentro.len() == 1 { t!("revisión", "review") } else { t!("revisiones", "reviews") },
            util::miles(dentro.iter().map(|a| a.1).sum()),
            if coste > 0.0 {
                let coste = idioma::decimales(format!("{coste:.2}"));
                tf!(", {coste} $ estimados", ", est. ${coste}")
            } else {
                String::new()
            }
        )
    };
    [
        linea(t!("Hoy", "Today"), 0),
        linea(t!("Últimos 7 días", "Last 7 days"), 6),
        linea(t!("Últimos 30 días", "Last 30 days"), 29),
    ]
    .join("\n")
}

/// Otro proveedor u otro modelo: sus veredictos no tienen por qué coincidir con los guardados.
pub fn olvidar_veredictos() {
    let _ = std::fs::remove_file(util::carpeta_datos().join("ia-veredictos.json"));
}

/// ¿Está Claude Code en el equipo? Se busca donde lo busca el motor (`claude_exe` en proveedores.rs).
pub fn hay_claude_code() -> bool {
    let en = |variable: &str, resto: &str| util::variable(variable).is_some_and(|c| c.join(resto).is_file());
    en("USERPROFILE", r".local\bin\claude.exe")
        || en("APPDATA", r"npm\node_modules\@anthropic-ai\claude-code\bin\claude.exe")
        || std::env::var_os("PATH")
            .is_some_and(|p| std::env::split_paths(&p).any(|c| c.join("claude.exe").is_file()))
}

// ───────────────────────────── Agente y primer inicio ─────────────────────────────

/// ¿Está puesto el agente para que arranque con Windows? (Lo decide el instalador; aquí se puede cambiar.)
pub fn arranca_agente() -> bool {
    ajustes::leer_texto(HKEY_CURRENT_USER, ajustes::RUN, ajustes::VALOR_RUN).is_some()
}

/// Lo elegido en el primer inicio.
pub fn guardar_primer_inicio(agente: bool, vulnerabilidades: bool) {
    ajustes::fijar_arranque(agente);
    ajustes::cambiar(ajustes::VULNERABILIDADES, Value::Bool(vulnerabilidades));
    ajustes::cambiar("FirstRunDone", Value::Bool(true));
}

/// El usuario eligió que el agente arrancara con Windows, pero su entrada de inicio falta o apunta a un .exe que ya no
/// existe: algo la ha borrado. La ventana avisa; nunca se restaura sola (sería lo que hace un programa malicioso).
pub fn falta_agente() -> bool {
    let elegido = ajustes::leer_texto(HKEY_CURRENT_USER, r"Software\WinGestor", "Agente");
    if elegido.as_deref() != Some("1") {
        return false;
    }
    ajustes::leer_texto(HKEY_CURRENT_USER, ajustes::RUN, ajustes::VALOR_RUN)
        .is_none_or(|orden| !Path::new(programa_de(&orden)).is_file())
}

/// El .exe de una orden: entre comillas o hasta el primer espacio.
fn programa_de(orden: &str) -> &str {
    match orden.strip_prefix('"') {
        Some(resto) => resto.split('"').next(),
        None => orden.split(' ').next(),
    }
    .unwrap_or_default()
}

/// Arranca el agente de esta carpeta si no está ya en marcha.
pub fn arrancar_agente() -> std::io::Result<()> {
    // SAFETY: el identificador se cierra enseguida.
    let en_marcha = unsafe {
        OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, w!(r"Local\WinGestor.Agente"))
            .map(|h| CloseHandle(h))
            .is_ok()
    };
    let exe = util::carpeta_programa().join("WinGestor.Agente.exe");
    if !en_marcha && exe.is_file() {
        std::process::Command::new(exe).spawn()?;
    }
    Ok(())
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn los_ajustes_conservan_lo_que_no_conocen() {
        let antes = json!({"Provider": "ClaudeCode", "Model": "opus", "ScriptFolders": ["D:\\x"], "Futuro": 1});
        let mut ia = Ia::desde(&antes);
        assert_eq!((ia.proveedor, ia.limite, ia.a_fondo), (CLAUDE_CODE, 60, true));
        assert_eq!(ia.modelo_programas_efectivo(), "sonnet");
        ia.proveedor = COMPATIBLE;
        ia.modelo = " ".into();
        let v = ia.sobre(Some(&antes));
        assert_eq!(v["ScriptFolders"][0], "D:\\x");
        assert_eq!((&v["Futuro"], &v["Provider"]), (&json!(1), &json!("OpenAiCompatible")));
        assert_eq!(Ia::desde(&v), ia);
        assert_eq!(ia.modelo_programas_efectivo(), "qwen3:8b");
        assert_eq!(Ia::desde(&Value::Null).proveedor, SIN_IA);
    }

    #[test]
    fn resumen_del_consumo() {
        let hoy = util::leer_iso("2026-12-22T00:00:00Z").unwrap();
        let t = "{\"Date\":\"2026-12-22T10:00:00Z\",\"InputTokens\":1000,\"OutputTokens\":200,\"CacheTokens\":34,\"CostUsd\":0.125}\n\
                 basura\n{\"Date\":\"2026-12-18T10:00:00Z\",\"InputTokens\":1,\"CostUsd\":0}\n";
        assert_eq!(
            resumir_consumo(t, hoy),
            "Hoy: 1 revisión, 1.234 tokens, 0,12 $ estimados\n\
             Últimos 7 días: 2 revisiones, 1.235 tokens, 0,12 $ estimados\n\
             Últimos 30 días: 2 revisiones, 1.235 tokens, 0,12 $ estimados"
        );
        assert_eq!(resumir_consumo("", hoy).lines().next(), Some("Hoy: nada"));
    }

    #[test]
    fn programa_de_la_entrada_de_inicio() {
        assert_eq!(programa_de(r#""C:\Mi carpeta\a.exe" --x"#), r"C:\Mi carpeta\a.exe");
        assert_eq!(programa_de(r"C:\a.exe --x"), r"C:\a.exe");
    }
}
