//! Ejecutar programas con límite de tiempo, sin ventana y sin pasar por la consola (los argumentos se pasan
//! uno a uno: nada de lo que llega por la tubería puede inyectar argumentos).

use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::ptr::null;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio_util::sync::CancellationToken;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

pub struct Salida {
    pub codigo: i32,
    pub salida: String,
    pub errores: String,
}

impl Salida {
    /// Salida y errores juntos (winget escribe los mensajes en las dos).
    pub fn todo(&self) -> String {
        format!("{}{}", self.salida, self.errores)
    }
}

/// Ejecuta `exe` y espera a que termine. Si se pasa de `limite` o se detiene el servicio, lo termina junto con
/// los procesos que haya lanzado (instaladores incluidos) y devuelve un error. `path`: el PATH que tendrá (None = el del
/// servicio).
pub async fn ejecutar(
    exe: &Path,
    argumentos: &[&str],
    carpeta: Option<&Path>,
    path: Option<OsString>,
    limite: Duration,
    cancelar: &CancellationToken,
) -> Result<Salida, String> {
    let nombre = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut orden = Command::new(exe);
    orden
        .args(argumentos)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    if let Some(carpeta) = carpeta {
        orden.current_dir(carpeta);
    }
    if let Some(path) = path {
        orden.env("PATH", path);
    }

    let mut hijo = orden.spawn().map_err(|e| tf!(
        "no se pudo iniciar {nombre}: {e}",
        "could not start {nombre}: {e}"
    ))?;
    let grupo = Grupo::con(&hijo);
    let mut salida = hijo.stdout.take().expect("stdout redirigido");
    let mut errores = hijo.stderr.take().expect("stderr redirigido");
    let leer_salida = tokio::spawn(async move {
        let mut bytes = Vec::new();
        let _ = salida.read_to_end(&mut bytes).await;
        bytes
    });
    let leer_errores = tokio::spawn(async move {
        let mut bytes = Vec::new();
        let _ = errores.read_to_end(&mut bytes).await;
        bytes
    });

    let estado = tokio::select! {
        estado = hijo.wait() => estado.map_err(|e| format!("{nombre}: {e}"))?,
        _ = tokio::time::sleep(limite) => {
            terminar(&mut hijo, grupo.as_ref());
            return Err(tf!(
                "{nombre} no ha terminado en {} minutos",
                "{nombre} did not finish within {} minutes",
                limite.as_secs() / 60
            ));
        }
        _ = cancelar.cancelled() => {
            terminar(&mut hijo, grupo.as_ref());
            return Err(t!("el servicio se está deteniendo", "the service is stopping").to_owned());
        }
    };

    // Si un proceso que lanzó sigue vivo con la salida abierta, no se espera por él indefinidamente.
    let leer = async { (leer_salida.await.unwrap_or_default(), leer_errores.await.unwrap_or_default()) };
    let (salida, errores) = tokio::time::timeout(Duration::from_secs(30), leer).await.unwrap_or_default();
    Ok(Salida {
        codigo: estado.code().unwrap_or(-1),
        salida: String::from_utf8_lossy(&salida).into_owned(),
        errores: String::from_utf8_lossy(&errores).into_owned(),
    })
}

fn terminar(hijo: &mut Child, grupo: Option<&Grupo>) {
    match grupo {
        Some(grupo) => grupo.terminar(),
        None => {
            let _ = hijo.start_kill();
        }
    }
}

/// Objeto de trabajo de Windows con el proceso y todo lo que lance, para poder terminarlos juntos. No se
/// terminan al cerrarlo: solo con [`Grupo::terminar`] (tras un fallo o una cancelación).
struct Grupo(HANDLE);

// SAFETY: un HANDLE de objeto de trabajo se puede usar desde cualquier hilo.
unsafe impl Send for Grupo {}
unsafe impl Sync for Grupo {}

impl Grupo {
    fn con(hijo: &Child) -> Option<Self> {
        let proceso = hijo.raw_handle()?;
        // SAFETY: objeto de trabajo sin nombre; el proceso es válido mientras viva `hijo`.
        unsafe {
            let grupo = CreateJobObjectW(null(), null());
            if grupo.is_null() {
                return None;
            }
            if AssignProcessToJobObject(grupo, proceso as HANDLE) == 0 {
                CloseHandle(grupo);
                return None;
            }
            Some(Self(grupo))
        }
    }

    fn terminar(&self) {
        // SAFETY: el objeto de trabajo es válido mientras viva `self`.
        unsafe { TerminateJobObject(self.0, 1) };
    }
}

impl Drop for Grupo {
    fn drop(&mut self) {
        // SAFETY: lo creó CreateJobObjectW.
        unsafe { CloseHandle(self.0) };
    }
}
