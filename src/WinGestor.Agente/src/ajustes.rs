//! Configuración que se cambia desde el menú del icono: `settings.json` (la misma clase AppSettings de
//! WinGestor.exe) y el arranque con Windows (clave Run del usuario).
//!
//! `settings.json` se lee y se escribe como JSON genérico, conservando el resto de campos y su orden: el agente
//! solo toca lo que cambia desde su menú.

use std::path::PathBuf;
use std::ptr::null_mut;

use serde_json::{Map, Value};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, RRF_RT_REG_SZ, RegCloseKey, RegDeleteKeyValueW,
    RegGetValueW, RegOpenKeyExW, RegSetKeyValueW,
};

use crate::idioma;
use crate::util::{self, ancho};

/// Consultar en OSV.dev las vulnerabilidades de los módulos de pip y npm (activado si no se ha elegido).
pub const VULNERABILIDADES: &str = "CheckVulnerabilities";

pub struct Ajustes {
    pub aplicar: String,
    pub intervalo_minutos: i64,
    pub pausado: bool,
    pub actualizar_app: bool,
    pub vulnerabilidades: bool,
    pub proveedor_ia: String,
}

fn archivo() -> PathBuf {
    util::carpeta_datos().join("settings.json")
}

pub fn leer_json() -> Map<String, Value> {
    std::fs::read_to_string(archivo())
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| match v {
            Value::Object(mapa) => Some(mapa),
            _ => None,
        })
        .unwrap_or_default()
}

/// ¿Se ha elegido ya cómo usar WinGestor (primer inicio de la ventana)?
pub fn configurado() -> bool {
    esta_configurado(&leer_json())
}

fn esta_configurado(json: &Map<String, Value>) -> bool {
    json.get("FirstRunDone").and_then(Value::as_bool).unwrap_or(false)
}

/// El idioma elegido ("es" o "en"), o None si es el de Windows.
pub fn idioma() -> Option<String> {
    idioma_de(&leer_json())
}

fn idioma_de(json: &Map<String, Value>) -> Option<String> {
    json.get(idioma::AJUSTE)
        .and_then(Value::as_str)
        .filter(|i| matches!(*i, "es" | "en"))
        .map(str::to_owned)
}

/// Pone los textos en el idioma elegido.
pub fn fijar_idioma() {
    idioma::fijar(idioma().as_deref());
}

pub fn elegir_idioma(elegido: Option<&str>) {
    cambiar(idioma::AJUSTE, elegido.map_or(Value::Null, Value::from));
    fijar_idioma();
}

/// Lo que usa el agente (con los mismos valores por defecto que AppSettings).
pub fn leer() -> Ajustes {
    let json = leer_json();
    Ajustes {
        aplicar: json.get("AutoApply").and_then(Value::as_str).unwrap_or("AllButMajor").to_owned(),
        intervalo_minutos: json.get("IntervalMinutes").and_then(Value::as_i64).filter(|m| *m > 0).unwrap_or(60),
        pausado: json.get("Paused").and_then(Value::as_bool).unwrap_or(false),
        actualizar_app: json.get("AutoUpdateApp").and_then(Value::as_bool).unwrap_or(true),
        vulnerabilidades: json.get(VULNERABILIDADES).and_then(Value::as_bool).unwrap_or(true),
        proveedor_ia: json
            .get("Ai")
            .and_then(|ia| ia.get("Provider"))
            .and_then(Value::as_str)
            .unwrap_or("None")
            .to_owned(),
    }
}

/// Cambia un campo de `settings.json` y conserva los demás.
pub fn cambiar(clave: &str, valor: Value) {
    let mut json = leer_json();
    json.insert(clave.to_owned(), valor);
    let _ = std::fs::create_dir_all(util::carpeta_datos());
    if let Ok(texto) = serde_json::to_string_pretty(&Value::Object(json)) {
        let _ = std::fs::write(archivo(), texto);
    }
}

// ------------------------------------------------------------------ Registro de Windows

pub const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const VALOR_RUN: &str = "WinGestor";

pub fn leer_texto(raiz: HKEY, clave: &str, valor: &str) -> Option<String> {
    let (clave, valor) = (ancho(clave), ancho(valor));
    let mut buffer = vec![0u16; 1024];
    let mut bytes = (buffer.len() * 2) as u32;
    // SAFETY: cadenas terminadas en cero; el buffer es propio y se pasa su tamaño en bytes.
    let codigo = unsafe {
        RegGetValueW(
            raiz,
            clave.as_ptr(),
            valor.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if codigo != 0 {
        return None;
    }
    let largo = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..largo]))
}

fn escribir_texto(clave: &str, valor: &str, texto: &str) {
    let (clave, valor, texto) = (ancho(clave), ancho(valor), ancho(texto));
    // SAFETY: cadenas terminadas en cero; se pasa el tamaño en bytes (con el cero final).
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            clave.as_ptr(),
            valor.as_ptr(),
            REG_SZ,
            texto.as_ptr().cast(),
            (texto.len() * 2) as u32,
        );
    }
}

/// ¿Arranca el agente al iniciar sesión?
pub fn arranca_con_windows() -> bool {
    leer_texto(HKEY_CURRENT_USER, RUN, VALOR_RUN).is_some()
}

/// Activa o quita el arranque con Windows. Como el menú del agente de siempre, también lo recuerda para el MSI
/// (`HKCU\Software\WinGestor\Agente`) y en `settings.json`.
pub fn fijar_arranque(activo: bool) {
    if activo {
        let exe = util::carpeta_programa().join("WinGestor.Agente.exe");
        escribir_texto(RUN, VALOR_RUN, &format!("\"{}\"", exe.display()));
    } else {
        let (clave, valor) = (ancho(RUN), ancho(VALOR_RUN));
        // SAFETY: cadenas terminadas en cero.
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, clave.as_ptr(), valor.as_ptr()) };
    }
    escribir_texto(r"Software\WinGestor", "Agente", if activo { "1" } else { "0" });
    cambiar("StartWithWindows", Value::Bool(activo));
}

/// ¿Está registrado el servicio de WinGestor (aunque esté detenido)?
pub fn servicio_instalado() -> bool {
    let clave = ancho(r"SYSTEM\CurrentControlSet\Services\WinGestor");
    let mut abierta: HKEY = null_mut();
    // SAFETY: cadena terminada en cero; la clave abierta se cierra enseguida.
    unsafe {
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, clave.as_ptr(), 0, KEY_READ, &mut abierta) != 0 {
            return false;
        }
        RegCloseKey(abierta);
    }
    true
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn sin_primer_inicio_no_esta_configurado() {
        let json = |t: &str| serde_json::from_str::<Map<String, Value>>(t).unwrap();
        assert!(!esta_configurado(&Map::new()));
        assert!(!esta_configurado(&json(r#"{"FirstRunDone":false,"Paused":false}"#)));
        assert!(esta_configurado(&json(r#"{"FirstRunDone":true}"#)));
    }

    #[test]
    fn idioma_elegido() {
        let de = |t: &str| idioma_de(&serde_json::from_str(t).unwrap());
        assert_eq!(de("{}"), None);
        assert_eq!(de(r#"{"Language":null}"#), None);
        assert_eq!(de(r#"{"Language":"fr"}"#), None);
        assert_eq!(de(r#"{"Language":"en"}"#).as_deref(), Some("en"));
    }
}
