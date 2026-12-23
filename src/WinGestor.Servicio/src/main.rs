//! Servicio de Windows de WinGestor (cuenta SYSTEM): actualiza con winget los programas instalados para todo el
//! equipo cuando se lo pide WinGestor por la tubería `WinGestor.Servicio`, sin avisos de UAC.
//!
//! ```text
//! WinGestor.Servicio.exe            lo arranca Windows como servicio (cuenta SYSTEM).
//! WinGestor.Servicio.exe --consola  pruebas: lo mismo en primer plano hasta pulsar Ctrl+C.
//! ```

// El primero: los demás usan sus macros.
#[macro_use]
#[path = "../../WinGestor.Motor/src/idioma.rs"]
mod idioma;
mod autoactualizacion;
mod limpieza;
mod procesos;
mod protocolo;
mod punto_restauracion;
mod registro;
mod seguridad;
mod sistema;
mod tuberia;
mod winget;

use std::ffi::OsString;
use std::process::ExitCode;
use std::sync::OnceLock;
use std::time::Duration;

use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use windows_service::service::{
    ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult, ServiceStatusHandle};
use windows_service::{define_windows_service, service_dispatcher};

pub const VERSION: &str = env!("WINGESTOR_VERSION");
const NOMBRE_SERVICIO: &str = "WinGestor";

/// Una sola operación de winget o de instalación a la vez: las peticiones de actualización y la
/// autoactualización del servicio (que lo detiene para reinstalarlo) nunca se solapan.
pub static BLOQUEO_WINGET: Mutex<()> = Mutex::const_new(());

fn main() -> ExitCode {
    idioma::fijar(None);
    if std::env::args().any(|a| a == "--consola") {
        registro::activar_consola();
        runtime().block_on(async {
            let cancelar = CancellationToken::new();
            let ctrl_c = cancelar.clone();
            tokio::spawn(async move {
                let _ = tokio::signal::ctrl_c().await;
                ctrl_c.cancel();
            });
            registro::escribir(&tf!(
                "Servicio {VERSION} en consola (winget: {})",
                "Service {VERSION} in console mode (winget: {})",
                winget::descripcion()
            ));
            tuberia::ejecutar(cancelar).await;
        });
        return ExitCode::SUCCESS;
    }

    if let Err(e) = service_dispatcher::start(NOMBRE_SERVICIO, servicio_ffi) {
        eprintln!("WinGestor.Servicio solo lo arranca Windows como servicio (para probarlo: --consola): {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("no se pudo crear el entorno de ejecución")
}

define_windows_service!(servicio_ffi, servicio);

fn servicio(_argumentos: Vec<OsString>) {
    // Sin carpeta de registro el servicio funciona igual.
    let _ = registro::preparar_carpeta();

    let cancelar = CancellationToken::new();
    static MOTIVO: OnceLock<&str> = OnceLock::new();
    let al_detener = cancelar.clone();
    let estado = match service_control_handler::register(NOMBRE_SERVICIO, move |control| match control {
        ServiceControl::Stop => {
            let _ = MOTIVO.set(t!("detenido", "stopped"));
            al_detener.cancel();
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Shutdown => {
            let _ = MOTIVO.set(t!("detenido al apagar el equipo", "stopped at system shutdown"));
            al_detener.cancel();
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    }) {
        Ok(estado) => estado,
        Err(e) => {
            registro::escribir(&tf!("No se pudo registrar el servicio: {e}", "Could not register the service: {e}"));
            return;
        }
    };

    informar(&estado, ServiceState::Running, Duration::ZERO);
    let entorno = runtime();
    entorno.block_on(async {
        let tarea = tokio::spawn(trabajar(cancelar.clone()));
        cancelar.cancelled().await;
        informar(&estado, ServiceState::StopPending, Duration::from_secs(15));
        let _ = tokio::time::timeout(Duration::from_secs(10), tarea).await;
    });
    entorno.shutdown_timeout(Duration::from_secs(2));
    registro::escribir(&tf!("Servicio {}", "Service {}", MOTIVO.get().copied().unwrap_or(t!("detenido", "stopped"))));
    informar(&estado, ServiceState::Stopped, Duration::ZERO);
}

fn informar(estado: &ServiceStatusHandle, situacion: ServiceState, espera: Duration) {
    let acepta = if situacion == ServiceState::Running {
        ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
    } else {
        ServiceControlAccept::empty()
    };
    let _ = estado.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: situacion,
        controls_accepted: acepta,
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: espera,
        process_id: None,
    });
}

async fn trabajar(cancelar: CancellationToken) {
    registro::escribir(&tf!(
        "Servicio {VERSION} iniciado (winget: {})",
        "Service {VERSION} started (winget: {})",
        winget::descripcion()
    ));
    if winget::buscar().is_some() {
        let version = winget::version(&cancelar).await;
        registro::escribir(&tf!("winget {version} como {}", "winget {version} as {}", sistema::usuario_actual()));
    }
    limpieza::ejecutar();
    tokio::spawn(autoactualizacion::ejecutar(cancelar.clone()));
    tuberia::ejecutar(cancelar).await;
}
