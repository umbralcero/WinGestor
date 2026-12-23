//! Tubería con nombre por la que WinGestor pide actualizaciones al servicio. Medidas de seguridad:
//!  - solo pueden conectarse los usuarios con sesión iniciada en el equipo (INTERACTIVE), nunca por red
//!    (se deniega NETWORK y se rechazan los clientes remotos);
//!  - la primera instancia se crea con FILE_FLAG_FIRST_PIPE_INSTANCE: si otro programa creó antes una tubería
//!    con este nombre (para hacerse pasar por el servicio), no se comparte con él;
//!  - los usuarios pueden leer y escribir, pero no crear instancias de la tubería;
//!  - solo hay dos peticiones: la versión y "actualizar un paquete de winget ya instalado", con Id validado;
//!    nunca se instala nada nuevo ni se ejecuta nada que llegue por la tubería;
//!  - como mucho 10 conexiones a la vez; las actualizaciones van de una en una, y cada petición queda en el
//!    registro con el usuario que la hizo.

use std::ffi::c_void;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::{NamedPipeServer, PipeMode, ServerOptions};
use tokio_util::sync::CancellationToken;
use windows_sys::Win32::System::Pipes::GetNamedPipeHandleStateW;

use crate::protocolo::{
    ACCION_ACTUALIZAR, ACCION_VERSION, ERROR_NO_INSTALADO, ERROR_PETICION, NOMBRE_TUBERIA, Peticion, Respuesta,
    id_valido,
};
use crate::seguridad::Descriptor;
use crate::{BLOQUEO_WINGET, VERSION, punto_restauracion, registro, sistema, winget};

const LONGITUD_MAXIMA: u64 = 4096;

/// Conexiones simultáneas como mucho: nadie puede saturar el servicio abriendo cientos.
const MAXIMO_CONEXIONES: usize = 10;

static CONEXIONES: AtomicUsize = AtomicUsize::new(0);

/// Resta una conexión al terminar de atenderla (también si algo falla a medias).
struct Conexion;

impl Drop for Conexion {
    fn drop(&mut self) {
        CONEXIONES.fetch_sub(1, Ordering::SeqCst);
    }
}

pub async fn ejecutar(cancelar: CancellationToken) {
    while !cancelar.is_cancelled() {
        if CONEXIONES.load(Ordering::SeqCst) >= MAXIMO_CONEXIONES {
            esperar(Duration::from_millis(500), &cancelar).await;
            continue;
        }

        // Sin conexiones abiertas no queda ninguna instancia nuestra: la que se crea ahora es la primera.
        let primera = CONEXIONES.load(Ordering::SeqCst) == 0;
        let servidor = match crear(primera) {
            Ok(servidor) => servidor,
            Err(e) => {
                // Con la primera instancia, un error aquí significa que otro programa ya había creado una tubería
                // con este nombre: no se comparte con él.
                let aviso = if primera { t!(
                    " (¿la ha creado otro programa?)",
                    " (did another program create it?)"
                ) } else { "" };
                registro::escribir(&tf!(
                    "No se pudo crear la tubería{aviso}: {e}",
                    "Could not create the pipe{aviso}: {e}"
                ));
                esperar(Duration::from_secs(10), &cancelar).await;
                continue;
            }
        };

        tokio::select! {
            conectado = servidor.connect() => if conectado.is_err() { continue },
            _ = cancelar.cancelled() => break,
        }

        CONEXIONES.fetch_add(1, Ordering::SeqCst);
        let conexion = Conexion;
        let cancelar = cancelar.clone();
        tokio::spawn(async move {
            atender(servidor, &cancelar).await;
            drop(conexion);
        });
    }
}

async fn esperar(tiempo: Duration, cancelar: &CancellationToken) {
    tokio::select! {
        _ = tokio::time::sleep(tiempo) => {},
        _ = cancelar.cancelled() => {},
    }
}

/// SYSTEM, administradores y la cuenta del propio servidor (para crear más instancias): todo. Usuarios con sesión
/// iniciada (IU): leer y escribir (0x12019b, sin FILE_CREATE_PIPE_INSTANCE). Red (NU): denegado.
fn crear(primera: bool) -> io::Result<NamedPipeServer> {
    let sddl = format!(
        "D:P(D;;FA;;;NU)(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;{})(A;;0x12019b;;;IU)",
        sistema::sid_actual()?
    );
    let descriptor = Descriptor::desde_sddl(&sddl)?;
    let mut atributos = descriptor.atributos();
    // SAFETY: los atributos y el descriptor al que apuntan viven hasta después de crear la tubería.
    unsafe {
        ServerOptions::new()
            .first_pipe_instance(primera)
            .reject_remote_clients(true)
            .pipe_mode(PipeMode::Byte)
            .max_instances(MAXIMO_CONEXIONES + 1)
            .create_with_security_attributes_raw(NOMBRE_TUBERIA, (&raw mut atributos).cast::<c_void>())
    }
}

async fn atender(servidor: NamedPipeServer, cancelar: &CancellationToken) {
    let mut flujo = BufReader::new(servidor);
    let mut usuario: Option<String> = None;
    while !cancelar.is_cancelled() {
        let linea = tokio::select! {
            linea = leer_linea(&mut flujo) => linea,
            _ = cancelar.cancelled() => None,
        };
        let Some(linea) = linea else { break };

        // Después de leer: Windows solo da el nombre del cliente cuando ya ha escrito algo en la tubería.
        let usuario = usuario.get_or_insert_with(|| nombre_del_cliente(flujo.get_ref()));
        let respuesta = responder(&linea, usuario, cancelar).await;
        let mut json = serde_json::to_string(&respuesta).unwrap_or_default();
        json.push('\n');
        if flujo.get_mut().write_all(json.as_bytes()).await.is_err() || flujo.get_mut().flush().await.is_err() {
            break; // El cliente se ha ido.
        }
    }
}

/// Lee una línea UTF-8 de como mucho LONGITUD_MAXIMA bytes (None si se cierra, falla o es más larga).
async fn leer_linea(flujo: &mut BufReader<NamedPipeServer>) -> Option<String> {
    let mut bytes = Vec::new();
    let leidos = flujo.take(LONGITUD_MAXIMA + 1).read_until(b'\n', &mut bytes).await.ok()?;
    if leidos == 0 || bytes.last() != Some(&b'\n') {
        return None;
    }
    bytes.pop();
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Usuario que ha abierto la conexión (solo para el registro).
fn nombre_del_cliente(servidor: &NamedPipeServer) -> String {
    let mut nombre = [0u16; 257];
    // SAFETY: el HANDLE es válido mientras viva `servidor`; el buffer es propio y se pasa su tamaño.
    let bien = unsafe {
        GetNamedPipeHandleStateW(
            servidor.as_raw_handle(),
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
            nombre.as_mut_ptr(),
            nombre.len() as u32,
        )
    };
    if bien == 0 {
        return t!("desconocido", "unknown").to_owned();
    }
    let largo = nombre.iter().position(|&c| c == 0).unwrap_or(nombre.len());
    String::from_utf16_lossy(&nombre[..largo])
}

async fn responder(linea: &str, usuario: &str, cancelar: &CancellationToken) -> Respuesta {
    let Ok(peticion) = serde_json::from_str::<Peticion>(linea) else {
        return Respuesta::fallo(ERROR_PETICION);
    };

    match (peticion.accion.as_deref(), peticion.id) {
        (Some(ACCION_VERSION), _) => Respuesta::version(VERSION),
        (Some(ACCION_ACTUALIZAR), Some(id)) if id_valido(&id) => actualizar(&id, usuario, cancelar).await,
        _ => Respuesta::fallo(ERROR_PETICION),
    }
}

async fn actualizar(id: &str, usuario: &str, cancelar: &CancellationToken) -> Respuesta {
    let _cerrojo = tokio::select! {
        cerrojo = BLOQUEO_WINGET.lock() => cerrojo,
        _ = cancelar.cancelled() => return Respuesta::fallo(t!(
            "el servicio se está deteniendo",
            "the service is stopping"
        )),
    };

    match winget::esta_instalado(id, cancelar).await {
        Ok(true) => {}
        Ok(false) => {
            registro::escribir(&tf!(
                "Rechazado {id} (pedido por {usuario}): no está instalado",
                "Rejected {id} (requested by {usuario}): not installed"
            ));
            return Respuesta::fallo(ERROR_NO_INSTALADO);
        }
        Err(e) => {
            registro::escribir(&tf!("Fallo al actualizar {id}: {e}", "Failed to update {id}: {e}"));
            return Respuesta::fallo(e);
        }
    }

    punto_restauracion::crear_si_toca(cancelar).await; // Como mucho uno al día.
    registro::escribir(&tf!("Actualizando {id} (pedido por {usuario})", "Updating {id} (requested by {usuario})"));
    match winget::actualizar(id, cancelar).await {
        Ok(()) => {
            registro::escribir(&tf!("Actualizado {id}", "Updated {id}"));
            Respuesta::bien()
        }
        Err(e) => {
            registro::escribir(&tf!("Fallo al actualizar {id}: {e}", "Failed to update {id}: {e}"));
            Respuesta::fallo(e)
        }
    }
}
