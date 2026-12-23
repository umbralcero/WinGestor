//! Conversación con el icono junto al reloj (`WinGestor.Agente.exe`), que lanza esta comprobación: por su tubería con
//! nombre `\\.\pipe\WinGestor.Agente.<sesión>`. El otro extremo es `src/WinGestor.Agente/src/trabajador.rs`: han de
//! cambiar a la vez.
//!
//! Seguridad: se comprueba que quien atiende la tubería es `WinGestor.Agente.exe` de la carpeta de este programa. El
//! icono, por su parte, solo acepta procesos que él mismo ha lanzado.
//!
//! Hacia el icono: una línea JSON por evento, `{"Tipo":"estado","Texto":…}` o
//! `{"Tipo":"aviso","Titulo":…,"Texto":…,"Error":…}`, después del saludo `{"Tipo":"hola","Version":1,"App":…}`.
//! Desde el icono: `{"Orden":"buscar"}` ("salir", "buscar", "intervalo", "buscar-version", "instalar-version"). Si la
//! conexión se cierra (el icono se ha cerrado) llega la orden "desconectado". Sin icono (p. ej. al probar a mano)
//! todo funciona igual, sin avisos.

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Value, json};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;

use crate::registro;
use crate::tuberia::Tuberia;
use crate::util;

/// Versión del protocolo: igual que `PROTOCOLO` en trabajador.rs (súbela en los dos a la vez).
pub const PROTOCOLO: u64 = 1;

/// La conexión con el icono (None si no hay icono o no es el de verdad).
fn conexion() -> &'static Mutex<Option<Arc<Tuberia>>> {
    static CONEXION: OnceLock<Mutex<Option<Arc<Tuberia>>>> = OnceLock::new();
    CONEXION.get_or_init(|| Mutex::new(conectar().map(Arc::new)))
}

pub fn nombre_tuberia() -> String {
    let mut sesion = 0;
    // SAFETY: consulta de la sesión de este proceso.
    unsafe { ProcessIdToSessionId(std::process::id(), &mut sesion) };
    format!(r"\\.\pipe\WinGestor.Agente.{sesion}")
}

fn conectar() -> Option<Tuberia> {
    let tuberia = Tuberia::abrir(&nombre_tuberia(), 5000)?;
    if !tuberia.servidor_es("WinGestor.Agente.exe") {
        registro::escribir(t!(
            "La tubería del agente no la atiende WinGestor.Agente.exe: no se usa",
            "The agent's pipe is not served by WinGestor.Agente.exe: not used"
        ));
        return None;
    }
    // Lo primero, el saludo con la versión del protocolo: el icono cierra la conexión si no coincide.
    tuberia.enviar(&hola()).ok()?;
    Some(tuberia)
}

pub fn hola() -> Value {
    json!({"Tipo": "hola", "Version": PROTOCOLO, "App": util::VERSION})
}

pub fn mensaje_estado(texto: &str) -> Value {
    json!({"Tipo": "estado", "Texto": texto})
}

pub fn mensaje_aviso(titulo: &str, texto: &str, error: bool) -> Value {
    json!({"Tipo": "aviso", "Titulo": titulo, "Texto": texto, "Error": error})
}

/// La orden de una línea que manda el icono (`{"Orden":"buscar"}`), o None si no lo es.
pub fn leer_orden(linea: &str) -> Option<String> {
    serde_json::from_str::<Value>(linea)
        .ok()?
        .get("Orden")?
        .as_str()
        .map(str::to_owned)
}

fn enviar(valor: &Value) {
    let Ok(conexion) = conexion().lock() else {
        return;
    };
    if let Some(t) = conexion.as_ref() {
        // Si falla, el icono se ha cerrado: ya llega "desconectado".
        let _ = t.enviar(valor);
    }
}

/// Lo que muestra el icono mientras se trabaja.
pub fn estado(texto: &str) {
    enviar(&mensaje_estado(texto));
}

/// Notificación de Windows (o globo del icono). El texto de los globos tiene un límite de 255 caracteres.
pub fn avisar(titulo: &str, texto: &str, error: bool) {
    let texto = if texto.chars().count() > 250 {
        format!("{}…", texto.chars().take(247).collect::<String>())
    } else {
        texto.to_owned()
    };
    enviar(&mensaje_aviso(titulo, &texto, error));
}

/// Lee las órdenes del icono en un hilo aparte y las manda por `ordenes`. Al cerrarse la conexión manda
/// "desconectado". Sin icono no hace nada.
pub fn escuchar(ordenes: Sender<String>) {
    let Some(tuberia) = conexion().lock().ok().and_then(|c| c.clone()) else {
        return;
    };
    std::thread::spawn(move || {
        tuberia.leer_lineas(|linea| {
            if let Some(orden) = leer_orden(linea) {
                // "salir" se atiende aquí mismo: la comprobación puede estar ocupada (o con la ventanita abierta).
                if orden == "salir" {
                    crate::comprobacion::salir_pedido();
                }
                let _ = ordenes.send(orden);
            }
        });
        let _ = ordenes.send("desconectado".to_owned());
    });
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn mismo_protocolo_que_el_icono() {
        let icono = include_str!("../../WinGestor.Agente/src/trabajador.rs");
        let linea = icono
            .lines()
            .find(|l| l.contains("const PROTOCOLO"))
            .unwrap();
        assert!(linea.ends_with(&format!("= {PROTOCOLO};")), "{linea}");
    }

    #[test]
    fn mensajes_como_los_espera_el_icono() {
        assert_eq!(
            mensaje_estado("Todo al día").to_string(),
            r#"{"Tipo":"estado","Texto":"Todo al día"}"#
        );
        assert_eq!(
            mensaje_aviso("Actualizados 2 elementos", "Ollama, Git", false).to_string(),
            r#"{"Tipo":"aviso","Titulo":"Actualizados 2 elementos","Texto":"Ollama, Git","Error":false}"#
        );
        assert_eq!(hola()["Version"], PROTOCOLO);
        assert_eq!(
            leer_orden(r#"{"Orden":"buscar"}"#).as_deref(),
            Some("buscar")
        );
        assert_eq!(leer_orden(r#"{"Tipo":"x"}"#), None);
        assert_eq!(leer_orden("no es json"), None);
    }
}
