//! Icono junto al reloj (Shell_NotifyIcon) y su menú nativo: texto al pasar el ratón, globos de aviso, menú con
//! el botón derecho (se crea cada vez que se abre), doble clic y clic en el globo. Si el Explorador se reinicia,
//! la ventana recibe "TaskbarCreated" y el icono se vuelve a poner con [`Icono::poner`].

use std::ptr::null_mut;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIM_SETVERSION, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyIcon, DestroyMenu, GetSystemMetrics, HICON, HMENU, IMAGE_ICON, LoadImageW,
    MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, PostMessageW, SM_CXSMICON, SetForegroundWindow,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_APP, WM_NULL,
};

use crate::util::{ancho, copiar_en};

/// Mensaje que manda Windows a la ventana cuando pasa algo en el icono.
pub const MENSAJE_ICONO: u32 = WM_APP + 1;
const ID_ICONO: u32 = 1;

pub struct Icono {
    ventana: HWND,
    icono: HICON,
    texto: String,
}

impl Icono {
    pub fn nuevo(ventana: HWND) -> Self {
        // SAFETY: el icono 1 lo graba build.rs en este mismo .exe.
        let icono = unsafe {
            let tamano = GetSystemMetrics(SM_CXSMICON);
            LoadImageW(GetModuleHandleW(null_mut()), 1 as _, IMAGE_ICON, tamano, tamano, 0)
        };
        let icono = Self { ventana, icono, texto: "WinGestor".to_owned() };
        icono.poner();
        icono
    }

    fn datos(&self, flags: u32) -> NOTIFYICONDATAW {
        // SAFETY: estructura de datos simple; todos sus campos admiten ceros.
        let mut datos: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        datos.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        datos.hWnd = self.ventana;
        datos.uID = ID_ICONO;
        datos.uFlags = flags;
        datos.uCallbackMessage = MENSAJE_ICONO;
        datos.hIcon = self.icono;
        copiar_en(&mut datos.szTip, &self.texto);
        datos
    }

    /// Pone el icono (al arrancar y cuando el Explorador se reinicia).
    pub fn poner(&self) {
        let mut datos = self.datos(NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP);
        // SAFETY: estructura completa y válida.
        unsafe {
            Shell_NotifyIconW(NIM_ADD, &datos);
            // Versión 4: el menú llega como WM_CONTEXTMENU (también con el teclado) y con la posición del icono.
            datos.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            Shell_NotifyIconW(NIM_SETVERSION, &datos);
        }
    }

    /// Texto al pasar el ratón (Windows admite 127 caracteres).
    pub fn fijar_texto(&mut self, texto: &str) {
        if self.texto == texto {
            return;
        }
        texto.clone_into(&mut self.texto);
        let datos = self.datos(NIF_TIP | NIF_SHOWTIP);
        // SAFETY: estructura completa y válida.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &datos) };
    }

    /// Globo de aviso (título hasta 63 caracteres, texto hasta 255).
    pub fn globo(&self, titulo: &str, texto: &str, aviso: bool) {
        let mut datos = self.datos(NIF_INFO);
        copiar_en(&mut datos.szInfoTitle, titulo);
        copiar_en(&mut datos.szInfo, texto);
        datos.dwInfoFlags = if aviso { NIIF_WARNING } else { NIIF_INFO };
        // SAFETY: estructura completa y válida.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &datos) };
    }

    pub fn quitar(&self) {
        let datos = self.datos(0);
        // SAFETY: estructura completa y válida.
        unsafe { Shell_NotifyIconW(NIM_DELETE, &datos) };
    }
}

impl Drop for Icono {
    fn drop(&mut self) {
        if !self.icono.is_null() {
            // SAFETY: lo cargó LoadImageW.
            unsafe { DestroyIcon(self.icono) };
        }
    }
}

/// Una opción del menú.
pub enum Entrada<A> {
    Opcion { texto: String, accion: Option<A>, marcada: bool },
    Submenu { texto: String, hijos: Vec<Entrada<A>> },
    Separador,
}

impl<A> Entrada<A> {
    pub fn opcion(texto: impl Into<String>, accion: A) -> Self {
        Self::Opcion { texto: texto.into(), accion: Some(accion), marcada: false }
    }

    pub fn casilla(texto: impl Into<String>, marcada: bool, accion: A) -> Self {
        Self::Opcion { texto: texto.into(), accion: Some(accion), marcada }
    }

    /// Texto gris que no se puede pulsar (estado, versión…).
    pub fn texto(texto: impl Into<String>, marcada: bool) -> Self {
        Self::Opcion { texto: texto.into(), accion: None, marcada }
    }
}

/// Muestra el menú en (x, y) y devuelve la acción elegida, si se elige alguna.
pub fn mostrar_menu<A: Copy>(ventana: HWND, x: i32, y: i32, entradas: &[Entrada<A>]) -> Option<A> {
    let mut acciones = Vec::new();
    // SAFETY: el menú se crea, se muestra y se destruye aquí; las cadenas viven hasta que se añaden.
    unsafe {
        let menu = CreatePopupMenu();
        rellenar(menu, entradas, &mut acciones);
        // Sin esto el menú no se cierra al hacer clic fuera (documentado en TrackPopupMenu).
        SetForegroundWindow(ventana);
        let elegida =
            TrackPopupMenuEx(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, x, y, ventana, null_mut());
        PostMessageW(ventana, WM_NULL, 0, 0);
        DestroyMenu(menu); // También destruye los submenús.
        (elegida > 0).then(|| acciones.get(elegida as usize - 1).copied()).flatten()
    }
}

/// # Safety
/// `menu` debe ser un menú válido.
unsafe fn rellenar<A: Copy>(menu: HMENU, entradas: &[Entrada<A>], acciones: &mut Vec<A>) {
    for entrada in entradas {
        // SAFETY: lo garantiza quien llama; las cadenas viven hasta que AppendMenuW las copia.
        unsafe {
            match entrada {
                Entrada::Separador => {
                    AppendMenuW(menu, MF_SEPARATOR, 0, null_mut());
                }
                Entrada::Submenu { texto, hijos } => {
                    let sub = CreatePopupMenu();
                    rellenar(sub, hijos, acciones);
                    AppendMenuW(menu, MF_POPUP | MF_STRING, sub as usize, ancho(texto).as_ptr());
                }
                Entrada::Opcion { texto, accion, marcada } => {
                    let mut flags = MF_STRING;
                    if *marcada {
                        flags |= MF_CHECKED;
                    }
                    let id = match accion {
                        Some(a) => {
                            acciones.push(*a);
                            acciones.len()
                        }
                        None => {
                            flags |= MF_GRAYED;
                            0
                        }
                    };
                    AppendMenuW(menu, flags, id, ancho(texto).as_ptr());
                }
            }
        }
    }
}
