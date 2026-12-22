//! Notificaciones modernas de Windows (las del centro de notificaciones), como «WinGestor».
//!
//! Windows las asocia a una aplicación por su identificador (AUMID). El MSI lo pone en el acceso directo del menú
//! Inicio (`System.AppUserModel.ID` = [`AUMID`], installer/Package.wxs). Sin ese acceso directo (una compilación de
//! desarrollo o una instalación antigua) Windows no las mostraría bien: entonces se usan los globos del icono.
//!
//! Al pulsarlas, mientras el agente está en marcha, se abre WinGestor (mensaje a la ventana del agente).
//! Respetan «No molestar» y el modo concentración, como cualquier notificación de Windows.

use std::path::PathBuf;
use std::sync::Mutex;

use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::core::{HSTRING, IInspectable};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Identificador de la aplicación (el mismo que el acceso directo del MSI).
pub const AUMID: &str = "umbralcero.WinGestor";

/// Mensaje a la ventana del agente: se ha pulsado una notificación.
pub const MENSAJE_PULSADA: u32 = WM_APP + 4;

/// Las notificaciones recientes: Windows solo avisa de que se pulsan mientras siguen vivas.
static RECIENTES: Mutex<Vec<ToastNotification>> = Mutex::new(Vec::new());
const MAX_RECIENTES: usize = 20;

/// El acceso directo del menú Inicio que crea el MSI (con el identificador).
fn acceso_directo() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(|a| PathBuf::from(a).join(r"Microsoft\Windows\Start Menu\Programs\WinGestor.lnk"))
}

/// ¿Se pueden usar? (si no, el agente muestra un globo).
pub fn disponibles() -> bool {
    acceso_directo().is_some_and(|a| a.is_file())
}

/// Texto seguro dentro del XML de la notificación.
fn escapar(texto: &str) -> String {
    texto
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn xml(titulo: &str, texto: &str) -> String {
    let lineas: String = texto.lines().take(3).map(|l| format!("<text>{}</text>", escapar(l))).collect();
    format!(
        r#"<toast launch="abrir"><visual><binding template="ToastGeneric"><text>{}</text>{lineas}</binding></visual></toast>"#,
        escapar(titulo)
    )
}

/// Muestra la notificación. Error si Windows no la acepta (el agente muestra entonces un globo).
pub fn mostrar(ventana: HWND, titulo: &str, texto: &str) -> windows::core::Result<()> {
    let documento = XmlDocument::new()?;
    documento.LoadXml(&HSTRING::from(xml(titulo, texto)))?;
    let notificacion = ToastNotification::CreateToastNotification(&documento)?;

    let ventana = ventana as usize;
    notificacion.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(move |_, _| {
        // SAFETY: la ventana vive mientras viva el agente; si ya no existe, PostMessageW solo falla.
        unsafe { PostMessageW(ventana as HWND, MENSAJE_PULSADA, 0, 0) };
        Ok(())
    }))?;

    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))?.Show(&notificacion)?;

    if let Ok(mut recientes) = RECIENTES.lock() {
        recientes.push(notificacion);
        let sobran = recientes.len().saturating_sub(MAX_RECIENTES);
        recientes.drain(..sobran);
    }
    Ok(())
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn xml_escapado_y_con_lineas() {
        let x = xml("Actualizados <2>", "Git & \"Node\"\nsegunda\ntercera\ncuarta");
        assert!(x.contains("<text>Actualizados &lt;2&gt;</text>"));
        assert!(x.contains("<text>Git &amp; &quot;Node&quot;</text>"));
        assert!(x.contains("<text>tercera</text>"));
        assert!(!x.contains("cuarta"), "como mucho tres líneas de texto");
    }
}
