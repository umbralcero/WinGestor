//! Los cuadros de Windows para elegir un archivo. Se abren desde el hilo de una tarea: la ventana sigue pintándose
//! mientras tanto, y Windows no deja pulsar en ella hasta que se elija.

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOLDERID_Documents, FOS_FORCEFILESYSTEM, FileOpenDialog, FileSaveDialog, IFileDialog, IShellItem, KF_FLAG_DEFAULT,
    SHGetKnownFolderItem, SIGDN_FILESYSPATH,
};
use windows::core::{Result, w};

use crate::lienzo::pcwstr;
use crate::util;

/// Dónde guardar la lista de programas (`guardar`) o cuál abrir. `None` si se cancela.
pub fn elegir_lista(ventana: HWND, guardar: bool) -> Result<Option<String>> {
    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            // SAFETY: empareja el CoInitializeEx de este hilo.
            unsafe { CoUninitialize() };
        }
    }
    // SAFETY: COM se inicia en este hilo y se cierra al final, después de soltar los cuadros; las cadenas viven
    // mientras se usan y la que devuelve Windows se libera aquí.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _com = Com;
        let clase = if guardar { &FileSaveDialog } else { &FileOpenDialog };
        let cuadro: IFileDialog = CoCreateInstance(clase, None, CLSCTX_INPROC_SERVER)?;
        let tipo = util::ancho(t!("Lista de programas (*.json)", "Program list (*.json)"));
        cuadro.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: pcwstr(&tipo),
            pszSpec: w!("*.json"),
        }])?;
        cuadro.SetDefaultExtension(w!("json"))?;
        cuadro.SetOptions(cuadro.GetOptions()? | FOS_FORCEFILESYSTEM)?;
        // La primera vez, en Documentos; después Windows recuerda la última carpeta.
        if let Ok(documentos) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_Documents, KF_FLAG_DEFAULT, None) {
            cuadro.SetDefaultFolder(&documentos)?;
        }
        let titulo = util::ancho(if guardar {
            t!("Guardar mi lista de programas", "Save my program list")
        } else {
            t!("Abrir una lista de programas", "Open a program list")
        });
        cuadro.SetTitle(pcwstr(&titulo))?;
        if guardar {
            let nombre = util::ancho(t!("mis-programas.json", "my-programs.json"));
            cuadro.SetFileName(pcwstr(&nombre))?;
        }
        // Cancelar también llega como error: no se distingue porque en los dos casos no hay archivo.
        if cuadro.Show(Some(ventana)).is_err() {
            return Ok(None);
        }
        let ruta = cuadro.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let texto = ruta.to_string();
        CoTaskMemFree(Some(ruta.0.cast()));
        Ok(Some(texto?))
    }
}
