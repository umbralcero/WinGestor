//! Los modelos de IA a los que se pregunta: Claude Code (la sesión del usuario), la API de Anthropic (SDK oficial,
//! con su clave) y servicios compatibles con la API de OpenAI (Ollama, LM Studio, vLLM…).
//!
//! Una pregunta normal no lleva herramientas: el modelo no puede ejecutar nada, ni leer archivos, ni navegar.
//! WinGestor le da los datos y solo devuelve texto (el veredicto en JSON).

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::ajustes::{Ia, Proveedor};
use crate::procesos::{self, Fallo};
use crate::{idioma, util};

/// Lo que gasta la IA: sesiones, tokens y coste estimado (el que daría la API; con suscripción no se cobra).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Uso {
    pub sesiones: i64,
    pub entrada: i64,
    pub salida: i64,
    /// Tokens leídos o escritos en la caché del modelo (más baratos que los de entrada).
    pub cache: i64,
    pub coste: f64,
    pub segundos: f64,
}

impl Uso {
    pub fn tokens(&self) -> i64 {
        self.entrada + self.salida + self.cache
    }

    pub fn menos(&self, antes: &Uso) -> Uso {
        Uso {
            sesiones: self.sesiones - antes.sesiones,
            entrada: self.entrada - antes.entrada,
            salida: self.salida - antes.salida,
            cache: self.cache - antes.cache,
            coste: self.coste - antes.coste,
            segundos: self.segundos - antes.segundos,
        }
    }
}

impl std::fmt::Display for Uso {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sesiones = if self.sesiones == 1 {
            t!("sesión", "session")
        } else {
            t!("sesiones", "sessions")
        };
        write!(
            f,
            "{} {sesiones}, {} tokens",
            self.sesiones,
            util::miles(self.tokens())
        )?;
        if self.cache > 0 {
            f.write_str(&tf!(
                " ({} de caché)",
                " ({} cached)",
                util::miles(self.cache)
            ))?;
        }
        if self.coste > 0.0 {
            let coste = idioma::decimales(format!("{:.2}", self.coste));
            f.write_str(&tf!(", {coste} $ estimados", ", est. ${coste}"))?;
        }
        write!(f, ", {:.0} s", self.segundos)
    }
}

enum Tipo {
    ClaudeCode,
    Anthropic {
        clave: String,
    },
    Compatible {
        endpoint: String,
        clave: Option<String>,
    },
}

/// Un proveedor de IA con un modelo, y lo que lleva gastado.
pub struct Modelo {
    tipo: Tipo,
    pub modelo: String,
    pub uso: Uso,
}

impl Modelo {
    /// El proveedor configurado con `modelo` (el de las bibliotecas o el de los programas).
    pub fn crear(ajustes: &Ia, modelo: String) -> Result<Self, String> {
        let tipo = match ajustes.provider {
            Proveedor::ClaudeCode => Tipo::ClaudeCode,
            Proveedor::Anthropic => Tipo::Anthropic {
                clave: leer_clave(Proveedor::Anthropic).ok_or(t!(
                    "falta la clave de API de Anthropic",
                    "the Anthropic API key is missing"
                ))?,
            },
            Proveedor::OpenAiCompatible => Tipo::Compatible {
                endpoint: ajustes.endpoint.clone(),
                clave: leer_clave(Proveedor::OpenAiCompatible),
            },
            Proveedor::None => {
                return Err(t!("la IA no está configurada", "the AI is not set up").to_owned());
            }
        };
        Ok(Self {
            tipo,
            modelo,
            uso: Uso::default(),
        })
    }

    pub fn nombre(&self) -> &'static str {
        match self.tipo {
            Tipo::ClaudeCode => "Claude Code",
            Tipo::Anthropic { .. } => t!("API de Anthropic", "Anthropic API"),
            Tipo::Compatible { .. } => t!("Compatible con OpenAI", "OpenAI-compatible"),
        }
    }

    pub fn es_claude_code(&self) -> bool {
        matches!(self.tipo, Tipo::ClaudeCode)
    }

    /// Una pregunta sin herramientas.
    pub fn preguntar(&mut self, sistema: &str, texto: &str) -> Result<String, String> {
        match &self.tipo {
            Tipo::ClaudeCode => self.claude(sistema, texto, "", &[], Duration::from_secs(5 * 60)),
            Tipo::Anthropic { clave } => {
                let cliente = anthropic::Client::new(clave.as_str())
                    .map_err(|e| tf!("API de Anthropic: {e}", "Anthropic API: {e}"))?;
                self.anthropic(&cliente, sistema, texto)
            }
            Tipo::Compatible { endpoint, clave } => {
                let (endpoint, clave) = (endpoint.clone(), clave.clone());
                self.compatible(&endpoint, clave.as_deref(), sistema, texto)
            }
        }
    }

    /// Investigación en internet (solo Claude Code): solo WebSearch y WebFetch, en una carpeta vacía y sin
    /// herramientas de archivos (--restricted). No puede leer nada del equipo, así que no hay nada que pueda filtrar.
    pub fn investigar(&mut self, sistema: &str, texto: &str) -> Result<String, String> {
        self.claude(
            sistema,
            texto,
            "WebSearch,WebFetch",
            &[],
            Duration::from_secs(12 * 60),
        )
    }

    /// Análisis del código (solo Claude Code): solo Read, Grep y Glob, limitados por --restricted a `carpetas`, y sin
    /// red ni órdenes. Puede leer tus proyectos, pero no tiene manera de enviar nada fuera ni de cambiar nada.
    pub fn inspeccionar(
        &mut self,
        sistema: &str,
        texto: &str,
        carpetas: &[String],
    ) -> Result<String, String> {
        self.claude(
            sistema,
            texto,
            "Read,Grep,Glob",
            carpetas,
            Duration::from_secs(12 * 60),
        )
    }

    // ---------- Claude Code ----------

    fn claude(
        &mut self,
        sistema: &str,
        texto: &str,
        herramientas: &str,
        carpetas: &[String],
        limite: Duration,
    ) -> Result<String, String> {
        let exe = claude_exe().ok_or(t!(
            "no se encuentra Claude Code (claude.exe); instálalo o elige otro proveedor",
            "Claude Code (claude.exe) was not found; install it or choose another provider"
        ))?;

        // --restricted: ignora la configuración del usuario (hooks, plugins…), quita las herramientas que ejecutan
        // código y confina las de archivos a las carpetas de trabajo. Lo que no está permitido se deniega solo.
        let mut argumentos: Vec<String> = [
            "-p",
            "--output-format",
            "json",
            "--restricted",
            "--strict-mcp-config",
            "--disable-slash-commands",
            "--no-session-persistence",
            "--permission-prompts",
            "none",
            "--tools",
            herramientas,
        ]
        .map(str::to_owned)
        .to_vec();
        if !herramientas.is_empty() {
            argumentos.push("--allowedTools".to_owned());
            argumentos.push(herramientas.replace(',', " "));
        }
        let modelo = self.modelo.replace('"', "");
        if !modelo.trim().is_empty() {
            argumentos.push("--model".to_owned());
            argumentos.push(modelo.trim().to_owned());
        }
        if carpetas.len() > 1 {
            argumentos.push("--add-dir".to_owned());
            argumentos.extend(
                carpetas[1..]
                    .iter()
                    .map(|c| c.trim_end_matches('\\').to_owned()),
            );
        }

        // Sin carpetas: una vacía y propia para esta consulta.
        let temporal = match carpetas.first() {
            Some(_) => None,
            None => Some(CarpetaVacia::crear()?),
        };
        let trabajo = match (&temporal, carpetas.first()) {
            (Some(t), _) => t.0.clone(),
            (None, Some(c)) => PathBuf::from(c),
            (None, None) => unreachable!(),
        };

        // Las instrucciones van en la entrada estándar junto a los datos: así no pasan por la línea de órdenes.
        let resultado = procesos::ejecutar_con_entrada(
            &exe,
            &argumentos,
            limite,
            Some(&trabajo),
            format!("{sistema}\n\n{texto}").as_bytes(),
        );
        drop(temporal);
        let salida = resultado.map_err(|f: Fallo| format!("Claude Code: {f}"))?;

        let json: Option<Value> = serde_json::from_str(salida.salida.trim()).ok();
        let mut respuesta = None;
        let mut error = !salida.exito();
        if let Some(json) = &json {
            respuesta = json["result"].as_str().map(str::to_owned);
            error |= json["is_error"].as_bool() == Some(true);
            // Lo que ha gastado la sesión (claude -p lo da en su JSON).
            self.uso.sesiones += 1;
            self.uso.coste += json["total_cost_usd"].as_f64().unwrap_or(0.0);
            self.uso.segundos += json["duration_ms"].as_f64().unwrap_or(0.0) / 1000.0;
            let uso = &json["usage"];
            let n = |nombre: &str| uso[nombre].as_i64().unwrap_or(0);
            self.uso.entrada += n("input_tokens");
            self.uso.salida += n("output_tokens");
            self.uso.cache += n("cache_read_input_tokens") + n("cache_creation_input_tokens");
        }

        match respuesta {
            Some(texto) if !error => Ok(texto),
            otra => {
                let mut detalle = otra.unwrap_or_else(|| salida.resumen_error());
                let minusculas = detalle.to_lowercase();
                if minusculas.contains("authenticate") || minusculas.contains("login") {
                    detalle.push_str(t!(
                        " (abre un terminal, ejecuta «claude» y escribe /login)",
                        " (open a terminal, run “claude” and type /login)"
                    ));
                }
                Err(format!("Claude Code: {detalle}"))
            }
        }
    }

    // ---------- API de Anthropic ----------

    fn anthropic(
        &mut self,
        cliente: &anthropic::Client,
        sistema: &str,
        texto: &str,
    ) -> Result<String, String> {
        use anthropic::types::beta::messages::{
            BetaFallbacksParam, BetaMessageParam, BetaStopReason, MessageCreateParams,
        };

        let parametros =
            MessageCreateParams::new(self.modelo.as_str(), [BetaMessageParam::user(texto)], 16000)
                .system(sistema)
                // Si un filtro de seguridad rechaza la petición, el propio servicio la repite con el modelo recomendado.
                .add_beta("server-side-fallback-2026-07-01")
                .fallbacks(BetaFallbacksParam::Default);

        let inicio = Instant::now();
        let motor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| tf!("API de Anthropic: {e}", "Anthropic API: {e}"))?;
        let mensaje = motor
            .block_on(cliente.beta().messages().create(parametros).send())
            .map_err(|e| tf!("API de Anthropic: {e}", "Anthropic API: {e}"))?;

        self.uso.sesiones += 1;
        self.uso.segundos += inicio.elapsed().as_secs_f64();
        self.uso.entrada += mensaje.usage.input_tokens;
        self.uso.salida += mensaje.usage.output_tokens;
        self.uso.cache += mensaje.usage.cache_read_input_tokens.unwrap_or(0)
            + mensaje.usage.cache_creation_input_tokens.unwrap_or(0);

        if matches!(mensaje.stop_reason, Some(BetaStopReason::Refusal)) {
            return Err(t!(
                "la IA ha rechazado la petición",
                "the AI refused the request"
            )
            .to_owned());
        }
        let texto = mensaje.text();
        if texto.is_empty() {
            return Err(t!("la IA no ha devuelto texto", "the AI returned no text").to_owned());
        }
        Ok(texto)
    }

    // ---------- Compatible con OpenAI ----------

    fn compatible(
        &mut self,
        endpoint: &str,
        clave: Option<&str>,
        sistema: &str,
        texto: &str,
    ) -> Result<String, String> {
        let url = format!("{}/chat/completions", endpoint.trim_end_matches('/'));
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(tf!(
                "dirección no válida: {endpoint}",
                "invalid address: {endpoint}"
            ));
        }
        let cuerpo = serde_json::json!({
            "model": self.modelo,
            "stream": false,
            "temperature": 0,
            // Sin response_format = json_object: con qwen3 en Ollama provoca bucles ("token repeat limit").
            // Si la respuesta no trae el JSON, el revisor repite la pregunta una vez.
            "messages": [
                {"role": "system", "content": sistema},
                {"role": "user", "content": texto},
            ],
        });

        let inicio = Instant::now();
        let mut peticion = crate::http::cliente()
            .post(&url)
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(10 * 60)))
            .build();
        if let Some(clave) = clave.filter(|c| !c.is_empty()) {
            peticion = peticion.header("Authorization", &format!("Bearer {clave}"));
        }
        let mut respuesta = peticion
            .send_json(&cuerpo)
            .map_err(|e| format!("{url}: {e}"))?;
        let estado = respuesta.status().as_u16();
        let texto = respuesta
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("{url}: {e}"))?;
        if !(200..300).contains(&estado) {
            let corto: String = texto.chars().take(300).collect();
            return Err(format!("{url}: HTTP {estado} {corto}"));
        }

        let json: Value = serde_json::from_str(&texto).map_err(|e| {
            tf!(
                "{url}: respuesta no válida: {e}",
                "{url}: invalid response: {e}"
            )
        })?;
        self.uso.sesiones += 1;
        self.uso.segundos += inicio.elapsed().as_secs_f64();
        self.uso.entrada += json["usage"]["prompt_tokens"].as_i64().unwrap_or(0);
        self.uso.salida += json["usage"]["completion_tokens"].as_i64().unwrap_or(0);
        json["choices"][0]["message"]["content"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| t!("la IA no ha devuelto texto", "the AI returned no text").to_owned())
    }
}

/// claude.exe: el instalador nativo, el de npm o el del PATH.
pub fn claude_exe() -> Option<PathBuf> {
    let mut candidatos = Vec::new();
    if let Some(perfil) = util::variable("USERPROFILE") {
        candidatos.push(perfil.join(r".local\bin\claude.exe"));
    }
    if let Some(datos) = util::variable("APPDATA") {
        candidatos.push(datos.join(r"npm\node_modules\@anthropic-ai\claude-code\bin\claude.exe"));
    }
    candidatos
        .into_iter()
        .find(|c| c.is_file())
        .or_else(|| procesos::en_path("claude.exe"))
}

/// Carpeta vacía y propia para una consulta; se borra al soltarla.
struct CarpetaVacia(PathBuf);

impl CarpetaVacia {
    fn crear() -> Result<Self, String> {
        let base = util::variable("TEMP").unwrap_or_else(std::env::temp_dir);
        let ruta = base.join(format!("WinGestor-ia-{}", util::aleatorio()));
        // create_dir falla si ya existe: nadie puede haberla preparado antes.
        fs::create_dir(&ruta).map_err(|e| {
            tf!(
                "no se pudo crear una carpeta temporal: {e}",
                "could not create a temporary folder: {e}"
            )
        })?;
        Ok(Self(ruta))
    }
}

impl Drop for CarpetaVacia {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// ---------- Claves de API ----------

/// Clave de API del proveedor, cifrada con DPAPI para el usuario actual (la guarda la ventana, en
/// `clave-<proveedor>.bin`). Nunca se escribe en settings.json ni en el registro del agente.
fn leer_clave(proveedor: Proveedor) -> Option<String> {
    let nombre = match proveedor {
        Proveedor::Anthropic => "anthropic",
        Proveedor::OpenAiCompatible => "openaicompatible",
        _ => return None,
    };
    let cifrada = fs::read(util::carpeta_datos().join(format!("clave-{nombre}.bin"))).ok()?;
    descifrar(&cifrada).filter(|c| !c.trim().is_empty())
}

/// DPAPI (CurrentUser) con la misma entropía que la ventana.
fn descifrar(datos: &[u8]) -> Option<String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CryptUnprotectData};

    const ENTROPIA: &[u8] = b"WinGestor.Ai.v1";
    let entrada = CRYPT_INTEGER_BLOB {
        cbData: datos.len() as u32,
        pbData: datos.as_ptr() as *mut u8,
    };
    let entropia = CRYPT_INTEGER_BLOB {
        cbData: ENTROPIA.len() as u32,
        pbData: ENTROPIA.as_ptr() as *mut u8,
    };
    let mut salida = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    // SAFETY: los búferes de entrada viven durante la llamada; el de salida lo reserva Windows y se libera con
    // LocalFree tras copiarlo.
    unsafe {
        if CryptUnprotectData(
            &entrada,
            std::ptr::null_mut(),
            &entropia,
            std::ptr::null(),
            std::ptr::null(),
            0,
            &mut salida,
        ) == 0
        {
            return None;
        }
        let bytes = std::slice::from_raw_parts(salida.pbData, salida.cbData as usize).to_vec();
        LocalFree(salida.pbData as _);
        String::from_utf8(bytes).ok()
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn uso_en_castellano() {
        let uso = Uso {
            sesiones: 2,
            entrada: 16,
            salida: 3757,
            cache: 64202,
            coste: 0.1337,
            segundos: 56.7,
        };
        assert_eq!(
            uso.to_string(),
            "2 sesiones, 67.975 tokens (64.202 de caché), 0,13 $ estimados, 57 s"
        );
        assert_eq!(
            Uso {
                sesiones: 1,
                ..Default::default()
            }
            .to_string(),
            "1 sesión, 0 tokens, 0 s"
        );
    }

    /// La petición a la API: modelo, sistema, 16000 tokens y el fallback del servidor ("default" con su beta).
    #[test]
    fn peticion_a_la_api_de_anthropic() {
        use anthropic::transport::mock::MockHttpClient;
        use anthropic::types::beta::messages::BetaMessage;

        let api = MockHttpClient::new();
        api.push_message(BetaMessage::mock(
            "{\"veredicto\": \"segura\", \"motivo\": \"ok\"}",
        ));
        let mut modelo = Modelo {
            tipo: Tipo::Anthropic {
                clave: String::new(),
            },
            modelo: "claude-opus-5-5".to_owned(),
            uso: Uso::default(),
        };
        let respuesta = modelo.anthropic(&api.client(), "sistema", "datos").unwrap();
        assert!(respuesta.contains("segura"));
        assert_eq!(modelo.uso.sesiones, 1);

        let peticion = api.last_request();
        let cuerpo = peticion.json();
        assert_eq!(cuerpo["model"], "claude-opus-5-5");
        assert_eq!(cuerpo["max_tokens"], 16000);
        assert_eq!(cuerpo["fallbacks"], "default");
        assert_eq!(cuerpo["system"], "sistema");
        assert_eq!(cuerpo["messages"][0]["role"], "user");
        assert!(
            peticion
                .header("anthropic-beta")
                .unwrap_or_default()
                .contains("server-side-fallback-2026-07-01")
        );
    }

    #[test]
    fn descifra_lo_que_cifra_dpapi() {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CryptProtectData};

        let texto = b"sk-prueba";
        let entropia = b"WinGestor.Ai.v1";
        let entrada = CRYPT_INTEGER_BLOB {
            cbData: texto.len() as u32,
            pbData: texto.as_ptr() as *mut u8,
        };
        let extra = CRYPT_INTEGER_BLOB {
            cbData: entropia.len() as u32,
            pbData: entropia.as_ptr() as *mut u8,
        };
        let mut salida = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: como en `descifrar`.
        let cifrado = unsafe {
            assert_ne!(
                CryptProtectData(
                    &entrada,
                    std::ptr::null(),
                    &extra,
                    std::ptr::null(),
                    std::ptr::null(),
                    0,
                    &mut salida
                ),
                0
            );
            let v = std::slice::from_raw_parts(salida.pbData, salida.cbData as usize).to_vec();
            LocalFree(salida.pbData as _);
            v
        };
        assert_eq!(descifrar(&cifrado).as_deref(), Some("sk-prueba"));
        assert_eq!(descifrar(b"basura"), None);
    }
}
