//! Programas abiertos: la mayoría de instaladores fallan si el programa se está usando (winget: "La aplicación se
//! está ejecutando actualmente"), así que se detectan antes de actualizar, se pregunta, se cierran como con la X y
//! se vuelven a abrir al terminar.

use std::collections::HashMap;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, FILETIME, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows_sys::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, PROCESSENTRY32W,
    Process32FirstW, Process32NextW, TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::RestartManager::{
    CCH_RM_SESSION_KEY, RM_UNIQUE_PROCESS, RmEndSession, RmRegisterResources, RmShutdown,
    RmStartSession,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GetWindow, GetWindowThreadProcessId, IsWindowVisible, PostMessageW,
    SW_SHOWNORMAL, WM_CLOSE,
};

use crate::carpetas;
use crate::modelo::{Fuente, Paquete};
use crate::registro;
use crate::util::{self, ancho, de_ancho};

/// Tiempo para contestar a la pregunta de un programa al cerrarlo ("¿cerrar 30 pestañas?").
const TIEMPO_PARA_CONTESTAR: Duration = Duration::from_secs(3 * 60);

const APPS: &str = r"shell:AppsFolder\";

/// Un proceso en marcha. Mantiene abierto su handle: así se sabe si ese mismo proceso (no otro con el mismo número)
/// sigue vivo.
pub struct Proceso {
    pub pid: u32,
    pub ruta: String,
    handle: HANDLE,
    inicio: u64,
}

// SAFETY: el handle de un proceso se puede usar desde cualquier hilo.
unsafe impl Send for Proceso {}
unsafe impl Sync for Proceso {}

impl Drop for Proceso {
    fn drop(&mut self) {
        // SAFETY: lo abrió OpenProcess.
        unsafe { CloseHandle(self.handle) };
    }
}

impl Proceso {
    pub fn vivo(&self) -> bool {
        // SAFETY: handle propio con permiso SYNCHRONIZE.
        unsafe { WaitForSingleObject(self.handle, 0) == WAIT_TIMEOUT }
    }

    /// Ventana principal: visible, de primer nivel y sin dueño.
    pub fn ventana(&self) -> Option<HWND> {
        if !self.vivo() {
            return None;
        }
        ventana_principal(self.pid)
    }

    fn carpeta(&self) -> String {
        Path::new(&self.ruta)
            .parent()
            .map(|p| carpetas::normalizar(&p.to_string_lossy()))
            .unwrap_or_default()
    }
}

/// Un paquete con algo abierto.
pub struct Abierta {
    /// Índice del paquete en la lista que se pasó a [`buscar`].
    pub indice: usize,
    pub nombre: String,
    pub procesos: Vec<std::sync::Arc<Proceso>>,
    /// Lo que se vuelve a abrir después de actualizar: ejecutables con ventana (o, si estaba escondido junto al reloj,
    /// su proceso principal). Las aplicaciones empaquetadas (MSIX) se abren por `shell:AppsFolder\<AUMID>`, porque su
    /// carpeta cambia con cada versión.
    pub reabrir: Vec<String>,
    /// Otros programas que tienen abierto algún archivo de este (Slack con la cámara virtual de OBS…): su instalador
    /// se niega a actualizar mientras tanto, así que también hay que cerrarlos.
    pub vinculados: Vec<String>,
    /// Si el propio programa está abierto (false: solo lo bloquean los vinculados).
    pub el_mismo: bool,
}

impl Abierta {
    /// "OBS Studio", o "OBS Studio (y Slack, Ollama, que usan sus archivos)".
    pub fn descripcion(&self) -> String {
        if self.vinculados.is_empty() {
            self.nombre.clone()
        } else {
            tf!(
                "{} (y {}, que usan sus archivos)",
                "{} (and {}, which are using its files)",
                self.nombre,
                self.vinculados.join(", ")
            )
        }
    }
}

/// Procesos en marcha (menos este) con su ruta.
fn procesos() -> Vec<std::sync::Arc<Proceso>> {
    let yo = std::process::id();
    let mut lista = Vec::new();
    for (pid, _) in instantanea() {
        if pid == yo || pid == 0 {
            continue;
        }
        // SAFETY: OpenProcess con permisos limitados; el handle pasa al Proceso, que lo cierra.
        let handle = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            )
        };
        if handle.is_null() {
            continue;
        }
        let Some(ruta) = ruta_de(handle) else {
            // SAFETY: handle propio.
            unsafe { CloseHandle(handle) };
            continue;
        };
        lista.push(std::sync::Arc::new(Proceso {
            pid,
            ruta,
            handle,
            inicio: inicio_de(handle),
        }));
    }
    lista
}

/// ¿Hay algún proceso de este ejecutable con una ventana visible?
pub fn con_ventana(exe: &Path) -> bool {
    let exe = exe.to_string_lossy();
    procesos()
        .iter()
        .any(|p| util::igual(&p.ruta, &exe) && p.ventana().is_some())
}

/// (pid, pid del padre) de todos los procesos.
fn instantanea() -> Vec<(u32, u32)> {
    let mut lista = Vec::new();
    // SAFETY: instantánea propia que se cierra al terminar; la estructura lleva su tamaño.
    unsafe {
        let foto = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if foto == INVALID_HANDLE_VALUE {
            return lista;
        }
        let mut entrada: PROCESSENTRY32W = std::mem::zeroed();
        entrada.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut hay = Process32FirstW(foto, &mut entrada) != 0;
        while hay {
            lista.push((entrada.th32ProcessID, entrada.th32ParentProcessID));
            hay = Process32NextW(foto, &mut entrada) != 0;
        }
        CloseHandle(foto);
    }
    lista
}

fn ruta_de(handle: HANDLE) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut largo = buffer.len() as u32;
    // SAFETY: búfer propio con su tamaño.
    (unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut largo) } != 0)
        .then(|| String::from_utf16_lossy(&buffer[..largo as usize]))
}

fn inicio_de(handle: HANDLE) -> u64 {
    let mut tiempos: [FILETIME; 4] = [FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    }; 4];
    let [creacion, salida, nucleo, usuario] = &mut tiempos;
    // SAFETY: estructuras propias.
    if unsafe { GetProcessTimes(handle, creacion, salida, nucleo, usuario) } == 0 {
        return u64::MAX;
    }
    (u64::from(creacion.dwHighDateTime) << 32) | u64::from(creacion.dwLowDateTime)
}

fn ventana_principal(pid: u32) -> Option<HWND> {
    struct Busqueda {
        pid: u32,
        ventana: HWND,
    }
    unsafe extern "system" fn cada(ventana: HWND, datos: LPARAM) -> i32 {
        // SAFETY: `datos` apunta a la Busqueda de abajo mientras dura EnumWindows.
        let busqueda = unsafe { &mut *(datos as *mut Busqueda) };
        let mut pid = 0;
        // SAFETY: funciones de consulta sobre una ventana que da Windows.
        unsafe {
            GetWindowThreadProcessId(ventana, &mut pid);
            if pid == busqueda.pid
                && IsWindowVisible(ventana) != 0
                && GetWindow(ventana, GW_OWNER).is_null()
            {
                busqueda.ventana = ventana;
                return 0;
            }
        }
        1
    }
    let mut busqueda = Busqueda {
        pid,
        ventana: null_mut(),
    };
    // SAFETY: la función de vuelta solo usa `busqueda` mientras dura la llamada.
    unsafe { EnumWindows(Some(cada), &mut busqueda as *mut Busqueda as LPARAM) };
    (!busqueda.ventana.is_null()).then_some(busqueda.ventana)
}

/// Paquetes de la lista (de winget o del registro, con carpeta propia) que tienen algún proceso en marcha dentro de su
/// carpeta, o que otro programa tiene cargado alguno de sus archivos (sus DLL), porque entonces su instalador
/// tampoco puede actualizarlo.
///
/// `vinculados`: paquetes en los que se buscan también los programas vinculados. La comprobación solo lo hace con los
/// que ya fallaron: una DLL de extensión del Explorador (7-Zip…) se carga en cualquier programa que abra un cuadro de
/// «Guardar como» y casi nunca impide actualizar.
pub fn buscar(paquetes: &[Paquete], vinculados: &dyn Fn(&Paquete) -> bool) -> Vec<Abierta> {
    let candidatos: Vec<(usize, String)> = paquetes
        .iter()
        .enumerate()
        .filter(|(_, p)| matches!(p.fuente(), Fuente::Winget | Fuente::Registro))
        .filter(|(_, p)| carpetas::es_propia(p.carpeta.as_deref()))
        .map(|(i, p)| {
            (
                i,
                carpetas::normalizar(p.carpeta.as_deref().unwrap_or_default()),
            )
        })
        .collect();
    if candidatos.is_empty() {
        return Vec::new();
    }
    let todos = procesos();
    let mut modulos: Option<Vec<(std::sync::Arc<Proceso>, Vec<String>)>> = None;

    let mut abiertas = Vec::new();
    for (indice, carpeta) in candidatos {
        let p = &paquetes[indice];
        let propios: Vec<std::sync::Arc<Proceso>> = todos
            .iter()
            .filter(|x| x.ruta.to_lowercase().starts_with(&carpeta))
            .cloned()
            .collect();
        let enlazados = if vinculados(p) {
            let modulos = modulos.get_or_insert_with(|| modulos_cargados(&todos));
            programas_vinculados(&carpeta, &propios, &todos, modulos)
        } else {
            Vec::new()
        };
        if propios.is_empty() && enlazados.is_empty() {
            continue;
        }
        let mut reabrir: Vec<String> = Vec::new();
        for objetivo in que_reabrir(&propios)
            .into_iter()
            .chain(enlazados.iter().flat_map(|(_, ps)| que_reabrir(ps)))
        {
            if !reabrir.iter().any(|r| util::igual(r, &objetivo)) {
                reabrir.push(objetivo);
            }
        }
        let mut nombres: Vec<String> = Vec::new();
        for (nombre, _) in &enlazados {
            if !nombres.iter().any(|n| util::igual(n, nombre)) {
                nombres.push(nombre.clone());
            }
        }
        let mut procesos = propios.clone();
        procesos.extend(enlazados.into_iter().flat_map(|(_, ps)| ps));
        abiertas.push(Abierta {
            indice,
            nombre: p.nombre.clone(),
            procesos,
            reabrir,
            vinculados: nombres,
            el_mismo: !propios.is_empty(),
        });
    }
    abiertas
}

/// Lo que se vuelve a abrir de un programa: sus procesos con ventana o, si no hay, el principal (el más antiguo).
fn que_reabrir(procesos: &[std::sync::Arc<Proceso>]) -> Vec<String> {
    let con_ventana: Vec<&std::sync::Arc<Proceso>> =
        procesos.iter().filter(|p| p.ventana().is_some()).collect();
    let elegidos = if con_ventana.is_empty() {
        procesos
            .iter()
            .min_by_key(|p| p.inicio)
            .into_iter()
            .collect()
    } else {
        con_ventana
    };
    elegidos
        .into_iter()
        .map(|p| aumid(p.handle).map_or_else(|| p.ruta.clone(), |a| format!("{APPS}{a}")))
        .collect()
}

fn aumid(handle: HANDLE) -> Option<String> {
    let mut buffer = [0u16; 512];
    let mut largo = buffer.len() as u32;
    // SAFETY: búfer propio con su tamaño. Falla (15703) si el proceso no es de una aplicación empaquetada.
    (unsafe { GetApplicationUserModelId(handle, &mut largo, buffer.as_mut_ptr()) } == 0)
        .then(|| de_ancho(&buffer))
        .filter(|a| !a.is_empty())
}

/// Programas que tienen cargada alguna DLL de la carpeta del paquete o de sus carpetas compañeras de ProgramData /
/// Archivos comunes (p. ej. `obs-studio-hook` junto a `obs-studio`). Cada uno con todos sus procesos (los de su misma
/// carpeta), para cerrarlo entero. Nunca procesos de Windows.
fn programas_vinculados(
    carpeta: &str,
    propios: &[std::sync::Arc<Proceso>],
    todos: &[std::sync::Arc<Proceso>],
    modulos: &[(std::sync::Arc<Proceso>, Vec<String>)],
) -> Vec<(String, Vec<std::sync::Arc<Proceso>>)> {
    let relacionadas = carpetas_relacionadas(carpeta);
    let mut carpetas_programa: Vec<String> = Vec::new();
    for (proceso, archivos) in modulos {
        if propios.iter().any(|p| p.pid == proceso.pid) {
            continue;
        }
        if !archivos
            .iter()
            .any(|f| relacionadas.iter().any(|r| f.starts_with(r)))
        {
            continue;
        }
        let Some(dir) = Path::new(&proceso.ruta)
            .parent()
            .map(|d| d.to_string_lossy().into_owned())
        else {
            continue;
        };
        if !carpetas::es_propia(Some(&dir)) {
            continue;
        }
        let dir = carpetas::normalizar(&dir);
        if !carpetas_programa.contains(&dir) {
            carpetas_programa.push(dir);
        }
    }
    carpetas_programa
        .into_iter()
        .map(|dir| {
            let hermanos: Vec<std::sync::Arc<Proceso>> = todos
                .iter()
                .filter(|x| x.ruta.to_lowercase().starts_with(&dir))
                .cloned()
                .collect();
            let principal = hermanos
                .iter()
                .find(|x| x.ventana().is_some())
                .or_else(|| hermanos.iter().min_by_key(|x| x.inicio))
                .map(|x| nombre_de_programa(&x.ruta))
                .unwrap_or_default();
            (principal, hermanos)
        })
        .collect()
}

fn carpetas_relacionadas(carpeta: &str) -> Vec<String> {
    let mut relacionadas = vec![carpeta.to_owned()];
    let hoja = Path::new(carpeta.trim_end_matches('\\'))
        .file_name()
        .map(|h| h.to_string_lossy().to_lowercase());
    let Some(hoja) = hoja.filter(|h| h.chars().count() >= 4) else {
        return relacionadas;
    };
    for raiz in ["ProgramData", "CommonProgramFiles"]
        .into_iter()
        .filter_map(util::variable)
    {
        let Ok(hijas) = std::fs::read_dir(&raiz) else {
            continue;
        };
        for hija in hijas.flatten() {
            if hija.file_type().is_ok_and(|t| t.is_dir())
                && hija
                    .file_name()
                    .to_string_lossy()
                    .to_lowercase()
                    .starts_with(&hoja)
            {
                let n = carpetas::normalizar(&hija.path().to_string_lossy());
                if !relacionadas.contains(&n) {
                    relacionadas.push(n);
                }
            }
        }
    }
    relacionadas
}

/// DLL cargadas (rutas en minúsculas) por los procesos de esta sesión que no son de Windows.
fn modulos_cargados(
    procesos: &[std::sync::Arc<Proceso>],
) -> Vec<(std::sync::Arc<Proceso>, Vec<String>)> {
    let windows = util::variable("SystemRoot")
        .map(|w| carpetas::normalizar(&w.to_string_lossy()))
        .unwrap_or_default();
    let mut mi_sesion = 0;
    // SAFETY: consulta de la sesión de este proceso.
    unsafe { ProcessIdToSessionId(std::process::id(), &mut mi_sesion) };
    let elegidos: Vec<&std::sync::Arc<Proceso>> = procesos
        .iter()
        .filter(|p| windows.is_empty() || !p.ruta.to_lowercase().starts_with(&windows))
        .filter(|p| {
            let mut sesion = u32::MAX;
            // SAFETY: consulta de la sesión de un proceso.
            unsafe { ProcessIdToSessionId(p.pid, &mut sesion) != 0 && sesion == mi_sesion }
        })
        .collect();
    std::thread::scope(|hilos| {
        let bloques: Vec<_> = elegidos
            .chunks(elegidos.len().div_ceil(8).max(1))
            .map(|bloque| {
                hilos.spawn(move || {
                    bloque
                        .iter()
                        .map(|p| ((*p).clone(), modulos_de(p.pid)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        bloques
            .into_iter()
            .flat_map(|b| b.join().unwrap_or_default())
            .filter(|(_, m)| !m.is_empty())
            .collect()
    })
}

fn modulos_de(pid: u32) -> Vec<String> {
    let mut lista = Vec::new();
    // SAFETY: instantánea propia que se cierra al terminar; la estructura lleva su tamaño.
    unsafe {
        let foto = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid);
        if foto == INVALID_HANDLE_VALUE {
            return lista;
        }
        let mut entrada: MODULEENTRY32W = std::mem::zeroed();
        entrada.dwSize = size_of::<MODULEENTRY32W>() as u32;
        let mut hay = Module32FirstW(foto, &mut entrada) != 0;
        while hay {
            lista.push(de_ancho(&entrada.szExePath).to_lowercase());
            hay = Module32NextW(foto, &mut entrada) != 0;
        }
        CloseHandle(foto);
    }
    lista
}

/// Nombre del programa según los datos de versión de su .exe; si no tiene (Ollama), el de su carpeta.
fn nombre_de_programa(exe: &str) -> String {
    for campo in ["ProductName", "FileDescription"] {
        if let Some(n) = dato_de_version(exe, campo).filter(|n| !n.trim().is_empty()) {
            return n.trim().to_owned();
        }
    }
    let ruta = Path::new(exe);
    let carpeta = ruta.parent();
    match carpeta
        .and_then(|c| c.file_name())
        .map(|n| n.to_string_lossy().into_owned())
    {
        Some(n)
            if carpetas::es_propia(carpeta.map(|c| c.to_string_lossy()).as_deref())
                && !n.eq_ignore_ascii_case("bin") =>
        {
            n
        }
        _ => ruta
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
    }
}

fn dato_de_version(exe: &str, campo: &str) -> Option<String> {
    let archivo = ancho(exe);
    // SAFETY: búferes propios con su tamaño; los punteros de VerQueryValueW apuntan dentro de `datos`.
    unsafe {
        let tamano = GetFileVersionInfoSizeW(archivo.as_ptr(), null_mut());
        if tamano == 0 {
            return None;
        }
        let mut datos = vec![0u8; tamano as usize];
        if GetFileVersionInfoW(archivo.as_ptr(), 0, tamano, datos.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let mut traduccion: *mut u16 = null_mut();
        let mut largo = 0u32;
        let (idioma, pagina) = if VerQueryValueW(
            datos.as_ptr().cast(),
            ancho(r"\VarFileInfo\Translation").as_ptr(),
            (&mut traduccion as *mut *mut u16).cast(),
            &mut largo,
        ) != 0
            && largo >= 4
        {
            (*traduccion, *traduccion.add(1))
        } else {
            (0x0409, 0x04B0)
        };
        let consulta = ancho(format!(r"\StringFileInfo\{idioma:04x}{pagina:04x}\{campo}"));
        let mut valor: *mut u16 = null_mut();
        if VerQueryValueW(
            datos.as_ptr().cast(),
            consulta.as_ptr(),
            (&mut valor as *mut *mut u16).cast(),
            &mut largo,
        ) == 0
            || valor.is_null()
            || largo == 0
        {
            return None;
        }
        Some(de_ancho(std::slice::from_raw_parts(valor, largo as usize)))
    }
}

// ------------------------------------------------------------------ Cerrar y volver a abrir

/// Cierre para actualizar. Primero como hacen los instaladores de Windows: el Gestor de reinicio avisa a cada
/// programa de que Windows necesita cerrarlo (como al apagar); los navegadores guardan la sesión y se cierran sin
/// preguntar. Después, como con la X. Los que se quedan junto al reloj sin ninguna ventana visible (Teams, Slack…) se
/// terminan, porque no tienen nada sin guardar a la vista. Los que siguen con una ventana visible (preguntando si
/// guardar cambios) no se tocan. Devuelve los índices (en `abiertas`) de los que siguen abiertos.
pub fn cerrar_para_actualizar(abiertas: &[&Abierta], espera: Duration) -> Vec<usize> {
    // Solo los procesos principales de cada carpeta (con ventana; si no hay, el más antiguo): los auxiliares sin
    // ventana (pestañas de un navegador, GPU…) hacen que Windows rechace el cierre entero, y ya los cierra el principal.
    let mut principales: Vec<&Proceso> = Vec::new();
    for a in abiertas {
        let mut por_carpeta: HashMap<String, Vec<&Proceso>> = HashMap::new();
        for p in a.procesos.iter().filter(|p| p.vivo()) {
            por_carpeta.entry(p.carpeta()).or_default().push(p);
        }
        for (_, grupo) in por_carpeta {
            let con_ventana: Vec<&Proceso> = grupo
                .iter()
                .copied()
                .filter(|p| p.ventana().is_some())
                .collect();
            if con_ventana.is_empty() {
                principales.extend(grupo.iter().copied().min_by_key(|p| p.inicio));
            } else {
                principales.extend(con_ventana);
            }
        }
    }
    let codigo = gestor_de_reinicio(&principales);
    let nombres: Vec<String> = abiertas.iter().map(|a| a.descripcion()).collect();
    registro::escribir(&tf!(
        "Gestor de reinicio: {} ({})",
        "Restart Manager: {} ({})",
        if codigo == 0 {
            t!("cerrados", "closed").to_owned()
        } else {
            tf!("código {codigo}", "code {codigo}")
        },
        nombres.join(", ")
    ));

    // Como con la X: WM_CLOSE a la ventana principal de cada proceso.
    for p in abiertas.iter().flat_map(|a| a.procesos.iter()) {
        if let Some(v) = p.ventana() {
            // SAFETY: ventana de otro proceso; WM_CLOSE solo le pide que se cierre.
            unsafe { PostMessageW(v, WM_CLOSE, 0, 0) };
        }
    }
    let vivos = |a: &Abierta| a.procesos.iter().any(|p| p.vivo());
    esperar(espera, || !abiertas.iter().any(|a| vivos(a)));
    // Si alguno sigue con una ventana visible, seguramente está preguntando algo: se da tiempo a contestar.
    esperar(TIEMPO_PARA_CONTESTAR, || {
        !abiertas
            .iter()
            .any(|a| a.procesos.iter().any(|p| p.ventana().is_some()))
    });

    let mut siguen = Vec::new();
    for (i, a) in abiertas.iter().enumerate() {
        let vivos: Vec<&std::sync::Arc<Proceso>> = a.procesos.iter().filter(|p| p.vivo()).collect();
        if vivos.is_empty() {
            continue;
        }
        if vivos.iter().any(|p| p.ventana().is_some()) {
            siguen.push(i);
            continue;
        }
        for p in &vivos {
            terminar_arbol(p);
        }
        esperar(Duration::from_secs(5), || !vivos.iter().any(|p| p.vivo()));
        if vivos.iter().any(|p| p.vivo()) {
            siguen.push(i);
        }
    }
    siguen
}

/// Cierre forzado de lo que sigue abierto (lo pide el usuario en la ventana: se pierde lo que no esté guardado).
pub fn forzar(abiertas: &[&Abierta]) {
    for p in abiertas
        .iter()
        .flat_map(|a| a.procesos.iter())
        .filter(|p| p.vivo())
    {
        terminar_arbol(p);
    }
}

fn esperar(limite: Duration, hecho: impl Fn() -> bool) {
    let fin = Instant::now() + limite;
    while Instant::now() < fin && !hecho() {
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Cierre forzado del proceso y de los que ha lanzado (último recurso: solo para los que no tienen ventana visible).
fn terminar_arbol(p: &Proceso) {
    let foto = instantanea();
    let mut pendientes = vec![p.pid];
    let mut todos = Vec::new();
    while let Some(pid) = pendientes.pop() {
        todos.push(pid);
        pendientes.extend(
            foto.iter()
                .filter(|(_, padre)| *padre == pid)
                .map(|(hijo, _)| *hijo)
                .filter(|h| !todos.contains(h)),
        );
    }
    for pid in todos {
        // El propio proceso, por su handle (así no se termina otro que haya heredado el número).
        let handle = if pid == p.pid {
            // SAFETY: OpenProcess sobre el mismo número; se comprueba que es el mismo proceso por su hora de inicio.
            unsafe {
                OpenProcess(
                    PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
                    0,
                    pid,
                )
            }
        } else {
            // SAFETY: OpenProcess para terminar un descendiente.
            unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) }
        };
        if handle.is_null() {
            continue;
        }
        // SAFETY: handle propio.
        unsafe {
            if pid != p.pid || inicio_de(handle) == p.inicio {
                TerminateProcess(handle, 1);
            }
            CloseHandle(handle);
        }
    }
}

/// Pide el cierre por el Gestor de reinicio, sin forzar. Devuelve el código de RmShutdown (0 = cerrados).
fn gestor_de_reinicio(procesos: &[&Proceso]) -> u32 {
    let unicos: Vec<RM_UNIQUE_PROCESS> = procesos
        .iter()
        .filter(|p| p.inicio != u64::MAX)
        .map(|p| RM_UNIQUE_PROCESS {
            dwProcessId: p.pid,
            ProcessStartTime: FILETIME {
                dwLowDateTime: p.inicio as u32,
                dwHighDateTime: (p.inicio >> 32) as u32,
            },
        })
        .collect();
    if unicos.is_empty() {
        return 0;
    }
    let mut sesion = 0u32;
    let mut clave = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    // SAFETY: búferes propios; la sesión se cierra siempre.
    unsafe {
        if RmStartSession(&mut sesion, 0, clave.as_mut_ptr()) != 0 {
            return u32::MAX;
        }
        let mut resultado = RmRegisterResources(
            sesion,
            0,
            null(),
            unicos.len() as u32,
            unicos.as_ptr(),
            0,
            null(),
        );
        if resultado == 0 {
            resultado = RmShutdown(sesion, 0, None);
        }
        RmEndSession(sesion);
        resultado
    }
}

/// Vuelve a abrir lo que se cerró. Devuelve el error, o None si se abrió.
pub fn reabrir(objetivo: &str) -> Option<String> {
    let nombre = Path::new(objetivo)
        .file_name()
        .map_or_else(|| objetivo.to_owned(), |n| n.to_string_lossy().into_owned());
    let (archivo, argumentos) = if objetivo.to_lowercase().starts_with(&APPS.to_lowercase()) {
        // Aplicación empaquetada: el Explorador la abre por su identificador, sea cual sea su versión.
        ("explorer.exe".to_owned(), Some(objetivo.to_owned()))
    } else {
        match ejecutable_movido(objetivo) {
            Some(exe) => (exe, None),
            None => {
                return Some(tf!(
                    "No se pudo volver a abrir {nombre} (ya no existe)",
                    "Could not reopen {nombre} (it no longer exists)"
                ));
            }
        }
    };
    let argumentos = argumentos.map(ancho);
    // SAFETY: textos terminados en cero.
    let resultado = unsafe {
        ShellExecuteW(
            null_mut(),
            ancho("open").as_ptr(),
            ancho(&archivo).as_ptr(),
            argumentos.as_ref().map_or(null(), |a| a.as_ptr()),
            null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecuteW devuelve un valor mayor que 32 si ha ido bien.
    if resultado as usize > 32 {
        None
    } else {
        Some(tf!(
            "No se pudo volver a abrir {nombre}",
            "Could not reopen {nombre}"
        ))
    }
}

/// Algunos programas (Squirrel: Discord, Slack de su web…) cambian de carpeta en cada versión (`app-1.2.3\x.exe`).
/// Si la ruta ya no existe se busca el lanzador de la carpeta superior o el mismo ejecutable en la carpeta hermana
/// más reciente.
fn ejecutable_movido(exe: &str) -> Option<String> {
    let ruta = Path::new(exe);
    if ruta.is_file() {
        return Some(exe.to_owned());
    }
    let nombre = ruta.file_name()?;
    let superior = ruta.parent()?.parent()?;
    let lanzador = superior.join(nombre);
    if lanzador.is_file() {
        return Some(lanzador.to_string_lossy().into_owned());
    }
    std::fs::read_dir(superior)
        .ok()?
        .flatten()
        .map(|d| d.path().join(nombre))
        .filter(|p| p.is_file())
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
        .map(|p| p.to_string_lossy().into_owned())
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn ve_sus_propios_procesos() {
        let lista = procesos();
        assert!(
            lista
                .iter()
                .any(|p| p.ruta.to_lowercase().ends_with("explorer.exe"))
        );
        assert!(lista.iter().all(|p| p.vivo()));
    }

    #[test]
    fn detecta_un_programa_abierto() {
        // Un proceso nuestro, en una carpeta propia, cuenta como "programa abierto".
        let carpeta = std::env::temp_dir().join(format!("wg-abierto-{}", util::aleatorio()));
        std::fs::create_dir_all(&carpeta).unwrap();
        let exe = carpeta.join("prueba.exe");
        std::fs::copy(std::env::var("ComSpec").unwrap(), &exe).unwrap();
        let mut hijo = std::process::Command::new(&exe)
            .args(["/c", "ping -n 30 127.0.0.1 >nul"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let paquete = Paquete {
            nombre: "Prueba".into(),
            fuente: Some(Fuente::Registro),
            carpeta: Some(carpeta.to_string_lossy().into_owned()),
            ..Default::default()
        };
        let abiertas = buscar(std::slice::from_ref(&paquete), &|_| false);
        let _ = hijo.kill();
        let _ = hijo.wait();
        let _ = std::fs::remove_dir_all(&carpeta);
        assert_eq!(abiertas.len(), 1);
        assert!(abiertas[0].el_mismo);
        assert_eq!(abiertas[0].reabrir.len(), 1);
    }

    #[test]
    fn nombre_desde_la_version() {
        let explorer = format!("{}\\explorer.exe", std::env::var("SystemRoot").unwrap());
        assert!(!nombre_de_programa(&explorer).is_empty());
    }
}
