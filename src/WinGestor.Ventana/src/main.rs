//! La ventana de WinGestor. El trabajo de verdad lo hace el motor (WinGestor.Motor.exe); aquí solo se ve y se manda.
#![windows_subsystem = "windows"]

// El primero: los demás usan sus macros.
#[macro_use]
#[path = "../../WinGestor.Motor/src/idioma.rs"]
mod idioma;
mod accesible;
mod ajustes_ia;
mod archivos;
mod campo;
mod configuracion;
mod historial;
mod inicio;
mod lienzo;
mod marco;
mod modelo;
mod motor;
mod principal;
mod recado;
mod tabla;
mod tareas;
mod tema;

// Piezas que comparten los programas de WinGestor: una sola copia de cada una.
#[path = "../../WinGestor.Agente/src/ajustes.rs"]
#[allow(dead_code)]
mod ajustes;
#[path = "../../WinGestor.Motor/src/registro.rs"]
#[allow(dead_code)]
mod registro;
#[path = "../../WinGestor.Motor/src/tuberia.rs"]
#[allow(dead_code)]
mod tuberia;
#[path = "../../WinGestor.Motor/src/util.rs"]
#[allow(dead_code)]
mod util;

fn main() {
    registro::anotar_fallos();
    ajustes::fijar_idioma();
    // La accesibilidad necesita que COM trabaje en el hilo de la ventana.
    // SAFETY: primera llamada a COM de este hilo.
    let _ = unsafe {
        windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED)
    };
    let modo = std::env::args().nth(1).unwrap_or_default();
    let abierta = match modo.as_str() {
        "--historial" => historial::abrir(None),
        "--ajustes-ia" => ajustes_ia::abrir(None),
        // «--tras-actualizar» lo pasa el MSI al volver a abrir la ventana: es la de siempre.
        _ if ajustes::configurado() => principal::abrir(),
        _ => inicio::abrir(),
    };
    match abierta {
        Ok(_) => marco::atender(),
        Err(e) => {
            registro::escribir(&tf!("No se pudo abrir la ventana: {e}", "Could not open the window: {e}"));
            let texto = util::ancho(tf!(
                "No se pudo abrir la ventana: {}",
                "Could not open the window: {}",
                e.message()
            ));
            // SAFETY: cadena terminada en cero.
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
                    None,
                    lienzo::pcwstr(&texto),
                    windows::core::w!("WinGestor"),
                    windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
                );
            }
            std::process::exit(1);
        }
    }
}
