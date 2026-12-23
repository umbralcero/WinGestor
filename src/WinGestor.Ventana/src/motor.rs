//! Cliente del motor: crea la tubería, lanza WinGestor.Motor.exe de esta carpeta, solo acepta ese proceso y le manda
//! órdenes. El protocolo está en ventana.rs del motor.

use std::collections::HashMap;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::tuberia::Tuberia;
use crate::util;

/// Igual que `PROTOCOLO` en ventana.rs del motor (lo comprueba una prueba).
const PROTOCOLO: u64 = 2;
fn cerrado() -> &'static str {
    t!("el motor de WinGestor se ha cerrado", "the WinGestor engine has closed")
}

/// Quién espera los eventos de cada orden, por su número. `None`: el motor ya no está.
type Pendientes = Mutex<Option<HashMap<u64, Sender<Value>>>>;

pub struct Motor {
    tuberia: Arc<Tuberia>,
    pendientes: Arc<Pendientes>,
    siguiente: Mutex<u64>,
}

fn abrir<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// SID del usuario actual, para que solo él pueda abrir la tubería.
fn sid_propio() -> Option<String> {
    // SAFETY: buffers propios con su tamaño; el testigo y la cadena se liberan aquí.
    unsafe {
        let mut testigo: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut testigo) == 0 {
            return None;
        }
        let mut buffer = [0u64; 32];
        let mut largo = 0;
        let ok = GetTokenInformation(
            testigo,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut largo,
        );
        CloseHandle(testigo);
        if ok == 0 {
            return None;
        }
        let mut cadena = std::ptr::null_mut();
        let sid = (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        if ConvertSidToStringSidW(sid, &mut cadena) == 0 {
            return None;
        }
        let n = (0..).take_while(|i| *cadena.add(*i) != 0).count();
        let texto = String::from_utf16_lossy(std::slice::from_raw_parts(cadena, n));
        LocalFree(cadena.cast());
        Some(texto)
    }
}

impl Motor {
    /// Lanza un motor y espera a que salude.
    pub fn lanzar() -> Result<Self, String> {
        let exe = util::carpeta_programa().join("WinGestor.Motor.exe");
        if !exe.is_file() {
            return Err(t!(
                "falta WinGestor.Motor.exe junto a WinGestor.exe",
                "WinGestor.Motor.exe is missing next to WinGestor.exe"
            ).into());
        }
        // SAFETY: solo genera un identificador aleatorio.
        let guid = unsafe { windows::Win32::System::Com::CoCreateGuid() }.map_err(|e| e.message())?;
        let nombre = format!("WinGestor.Ventana.{:032x}", guid.to_u128());
        let sid = sid_propio().ok_or(t!("no se pudo saber qué usuario es", "could not identify the current user"))?;
        let tuberia = Tuberia::crear(
            &format!(r"\\.\pipe\{nombre}"),
            &format!("D:P(A;;GRGW;;;{sid})"),
        )
        .map_err(|e| e.to_string())?;

        // Sin redirigir la entrada ni la salida: los antivirus lo confunden con un programa malicioso.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let proceso = std::process::Command::new(exe)
            .args(["--ventana", &nombre])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| tf!("no se pudo lanzar el motor: {e}", "could not start the engine: {e}"))?;
        if !tuberia.esperar_cliente(Some(proceso.as_raw_handle().cast())) {
            return Err(t!("el motor de WinGestor no responde", "the WinGestor engine is not responding").into());
        }
        if tuberia.pid_cliente() != Some(proceso.id()) {
            return Err(t!(
                "se ha conectado otro proceso en lugar del motor de WinGestor",
                "another process connected instead of the WinGestor engine"
            ).into());
        }

        let motor = Self {
            tuberia: Arc::new(tuberia),
            pendientes: Arc::new(Mutex::new(Some(HashMap::new()))),
            siguiente: Mutex::new(0),
        };
        let (saludo, saludado) = channel();
        let (tuberia, pendientes) = (motor.tuberia.clone(), motor.pendientes.clone());
        std::thread::spawn(move || {
            let mut saludo = Some(saludo);
            tuberia.leer_lineas(|linea| {
                let Ok(v) = serde_json::from_str::<Value>(linea) else {
                    return;
                };
                if let Some(s) = saludo.take() {
                    let _ = s.send(v["Tipo"] == "hola" && v["Version"].as_u64() == Some(PROTOCOLO));
                    return;
                }
                let n = v["N"].as_u64().unwrap_or_default();
                let mut p = abrir(&pendientes);
                if let Some(p) = p.as_mut() {
                    if v["Tipo"] == "fin" {
                        if let Some(quien) = p.remove(&n) {
                            let _ = quien.send(v);
                        }
                    } else if let Some(quien) = p.get(&n) {
                        let _ = quien.send(v);
                    }
                }
            });
            // Quien esperaba algo se entera: su canal se cierra.
            *abrir(&pendientes) = None;
        });
        match saludado.recv_timeout(Duration::from_secs(20)) {
            Ok(true) => Ok(motor),
            Ok(false) => Err(t!(
                "el motor de WinGestor es de otra versión",
                "the WinGestor engine is a different version"
            ).into()),
            Err(_) => Err(t!("el motor de WinGestor no responde", "the WinGestor engine is not responding").into()),
        }
    }

    /// El motor de la ventana principal; si se ha cerrado, se lanza otro.
    pub fn compartido() -> Result<Arc<Self>, String> {
        static MOTOR: Mutex<Option<Arc<Motor>>> = Mutex::new(None);
        let mut m = abrir(&MOTOR);
        if let Some(m) = m.as_ref()
            && abrir(&m.pendientes).is_some()
        {
            return Ok(m.clone());
        }
        let nuevo = Arc::new(Self::lanzar()?);
        *m = Some(nuevo.clone());
        Ok(nuevo)
    }

    /// Manda una orden y espera a que termine; `evento` recibe lo que llega mientras tanto.
    pub fn pedir(&self, orden: &str, mut datos: Value, evento: &mut dyn FnMut(&Value)) -> Result<Value, String> {
        let n = {
            let mut n = abrir(&self.siguiente);
            *n += 1;
            *n
        };
        datos["N"] = json!(n);
        datos["Orden"] = json!(orden);
        let (envio, eventos) = channel();
        abrir(&self.pendientes).as_mut().ok_or_else(cerrado)?.insert(n, envio);
        self.tuberia.enviar(&datos).map_err(|_| cerrado())?;
        loop {
            let v = eventos.recv().map_err(|_| cerrado())?;
            if v["Tipo"] != "fin" {
                evento(&v);
            } else if let Some(e) = v["Error"].as_str() {
                return Err(e.to_owned());
            } else {
                return Ok(v);
            }
        }
    }
}

#[cfg(test)]
mod pruebas {
    #[test]
    fn mismo_protocolo_que_el_motor() {
        let motor = include_str!("../../WinGestor.Motor/src/ventana.rs");
        let linea = motor.lines().find(|l| l.contains("const PROTOCOLO")).unwrap();
        assert!(linea.ends_with(&format!("= {};", super::PROTOCOLO)), "{linea}");
    }
}
