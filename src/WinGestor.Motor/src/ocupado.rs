//! Si estás jugando, presentando o con algo a pantalla completa, el agente espera: ni ventanitas que te saquen del
//! juego, ni instaladores que den tirones. Juegos (Direct3D) y modo presentación, según Windows; el "ocupado" de
//! Windows también salta con «No molestar» activado, así que en ese caso se comprueba de verdad que la ventana de
//! delante ocupa todo su monitor (y no es el escritorio). Igual que ocupado.rs del icono.

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows_sys::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowRect,
};

/// Qué estás haciendo que no conviene interrumpir, o None si se puede trabajar.
pub fn motivo() -> Option<&'static str> {
    let mut estado = 0;
    // SAFETY: solo rellena `estado`.
    if unsafe { SHQueryUserNotificationState(&mut estado) } != 0 {
        return None;
    }
    match estado {
        QUNS_RUNNING_D3D_FULL_SCREEN => Some(t!("estás jugando", "you are playing a game")),
        QUNS_PRESENTATION_MODE => Some(t!("estás presentando", "you are presenting")),
        QUNS_BUSY if delante_a_pantalla_completa() => Some(t!(
            "hay una aplicación a pantalla completa",
            "an app is in full screen"
        )),
        _ => None,
    }
}

fn delante_a_pantalla_completa() -> bool {
    // SAFETY: llamadas de consulta con estructuras propias.
    unsafe {
        let ventana = GetForegroundWindow();
        let mut rect: RECT = std::mem::zeroed();
        if ventana.is_null() || GetWindowRect(ventana, &mut rect) == 0 {
            return false;
        }

        // El escritorio y la barra de tareas también "ocupan" la pantalla.
        let mut clase = [0u16; 256];
        let largo = GetClassNameW(ventana, clase.as_mut_ptr(), clase.len() as i32).max(0) as usize;
        let clase = String::from_utf16_lossy(&clase[..largo]);
        if matches!(
            clase.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        ) {
            return false;
        }

        let monitor = MonitorFromWindow(ventana, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 {
            return false;
        }
        let m = info.rcMonitor;
        rect.left <= m.left && rect.top <= m.top && rect.right >= m.right && rect.bottom >= m.bottom
    }
}
