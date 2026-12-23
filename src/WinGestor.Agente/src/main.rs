//! Agente de WinGestor: el icono junto al reloj. Está siempre en marcha y gasta muy poco; el trabajo de verdad
//! (buscar y aplicar actualizaciones, la IA, la ventanita de "reiniciar para actualizar") lo hace
//! `WinGestor.Motor.exe --comprobar`, que este agente lanza cuando toca y que se cierra al terminar.
//!
//! - Cada 30 s mira si toca comprobar (la hora la guarda la comprobación en `agente-estado.json`). No lanza nada
//!   en pausa ni mientras juegas, presentas o tienes algo a pantalla completa.
//! - El menú cambia `settings.json` (la misma configuración que lee WinGestor.exe) y lanza WinGestor.exe para lo
//!   que necesita ventanas: la principal, el historial, los ajustes de la IA, instalar el servicio.
//! - Se cierra con la señal `Local\WinGestor.Agente.Salir` (la usan el instalador y la autoactualización), sin que
//!   nadie tenga que terminar el proceso, o cuando se lo pide Windows Installer (WM_CLOSE); la comprobación en
//!   marcha se cierra con él.
//! - Una sola instancia por sesión (mutex `Local\WinGestor.Agente`, que también consulta la ventana).

#![windows_subsystem = "windows"]

// El primero: los demás usan sus macros.
#[macro_use]
#[path = "../../WinGestor.Motor/src/idioma.rs"]
mod idioma;
mod ajustes;
mod estado;
mod icono;
mod notificacion;
mod ocupado;
mod registro;
mod trabajador;
mod util;

use std::cell::{Cell, RefCell};
use std::ptr::null_mut;
use std::time::Duration;

use serde_json::Value;
use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{CreateEventW, CreateMutexW, INFINITE, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::NIN_BALLOONUSERCLICK;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, KillTimer, MSG, PostMessageW, PostQuitMessage,
    RegisterClassExW, RegisterWindowMessageW, SetTimer, TranslateMessage, WM_APP, WM_CLOSE, WM_CONTEXTMENU,
    WM_LBUTTONDBLCLK, WM_TIMER, WNDCLASSEXW,
};

use icono::{Entrada, Icono, MENSAJE_ICONO};
use trabajador::{Canal, Evento, MENSAJE_EVENTO, Proceso};
use util::ancho;

const VERSION: &str = env!("WINGESTOR_VERSION");
const MENSAJE_SALIR: u32 = WM_APP + 3;
const TEMPORIZADOR: usize = 1;
const CADA_MS: u32 = 30_000;

/// Primera comprobación a los 2 minutos de arrancar (no ralentizar el inicio de sesión); la versión de WinGestor,
/// a los 5.
const ESPERA_PRIMERA: i64 = 2 * 60;
const ESPERA_APP: i64 = 5 * 60;

#[derive(Clone, Copy)]
enum Accion {
    Abrir,
    BuscarAhora,
    Aplicar(&'static str, &'static str),
    Intervalo(&'static str, i64),
    Pausar,
    Arranque,
    Idioma(&'static str, Option<&'static str>),
    InstalarServicio,
    AjustesIa,
    Historial,
    InstalarVersion,
    BuscarVersion,
    ActualizarApp,
    Vulnerabilidades,
    Salir,
}

struct Agente {
    ventana: HWND,
    icono: Icono,
    inicio: i64,
    canal: Canal,
    /// La comprobación en marcha (como mucho una).
    comprobacion: Option<Proceso>,
    /// Tareas del menú en marcha (instalar el servicio…), para recoger sus avisos.
    tareas: Vec<Proceso>,
    siguiente_id: u32,
    /// Lo último que ha contado la comprobación en marcha.
    texto_vivo: Option<String>,
    /// Por qué se está esperando (juego, presentación…).
    ocupado: Option<&'static str>,
    /// Ya se ha mirado en esta sesión si hay versión nueva de WinGestor.
    app_mirada: bool,
}

thread_local! {
    static AGENTE: RefCell<Option<Agente>> = const { RefCell::new(None) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

/// Ejecuta `f` con el agente. Si ya se está usando (un menú abierto sigue procesando mensajes), no hace nada: lo
/// pendiente se recoge en el siguiente mensaje.
fn con_agente<R>(f: impl FnOnce(&mut Agente) -> R) -> Option<R> {
    AGENTE.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

fn main() {
    registro::anotar_fallos();
    ajustes::fijar_idioma();
    // Recién instalado, el MSI ya lo pone en el arranque de Windows: hasta que se elija en el primer inicio de la
    // ventana (que lo arranca al terminar) no hace nada, ni comprobar ni actualizar.
    if !ajustes::configurado() {
        registro::escribir(t!(
            "Agente cerrado: falta el primer inicio (abre WinGestor para elegir cómo usarlo)",
            "Agent closed: first-time setup is pending (open WinGestor to choose how to use it)"
        ));
        return;
    }
    // WinRT (notificaciones de Windows). Multihilo: Windows avisa de que se pulsan desde otro hilo.
    // SAFETY: se inicializa una vez, al principio, en el hilo principal.
    unsafe {
        let _ = windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED);
    }
    // SAFETY: llamadas de Windows con cadenas terminadas en cero; los objetos duran lo que el proceso.
    unsafe {
        let nombre = ancho(r"Local\WinGestor.Agente");
        let _instancia = CreateMutexW(null_mut(), 1, nombre.as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return; // Ya hay un agente en marcha en esta sesión.
        }

        let clase = ancho("WinGestor.Icono");
        let modulo = GetModuleHandleW(null_mut());
        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(procesar);
        wc.hInstance = modulo;
        wc.lpszClassName = clase.as_ptr();
        RegisterClassExW(&wc);
        // Ventana oculta normal (no "solo mensajes"): esas no reciben TaskbarCreated, que se envía a todas.
        let ventana = CreateWindowExW(
            0,
            clase.as_ptr(),
            clase.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            modulo,
            null_mut(),
        );
        if ventana.is_null() {
            return;
        }
        TASKBAR_CREATED.with(|t| t.set(RegisterWindowMessageW(ancho("TaskbarCreated").as_ptr())));

        let agente = Agente::nuevo(ventana);
        AGENTE.with(|a| *a.borrow_mut() = Some(agente));
        SetTimer(ventana, TEMPORIZADOR, CADA_MS, None);
        escuchar_salida(ventana);
        registro::escribir(&tf!("Agente {VERSION} iniciado", "Agent {VERSION} started"));
        con_agente(Agente::actualizar_texto);

        let mut mensaje: MSG = std::mem::zeroed();
        while GetMessageW(&mut mensaje, null_mut(), 0, 0) > 0 {
            TranslateMessage(&mensaje);
            DispatchMessageW(&mensaje);
        }
    }
}

/// Señal con nombre para pedir al agente que se cierre (la usan el instalador y la autoactualización). Cerrarlo
/// así, en vez de terminar el proceso, evita que el instalador "mate procesos", un comportamiento que los
/// antivirus asocian al malware.
fn escuchar_salida(ventana: HWND) {
    let nombre = ancho(r"Local\WinGestor.Agente.Salir");
    // SAFETY: cadena terminada en cero; el evento dura lo que el proceso.
    let senal = unsafe { CreateEventW(null_mut(), 0, 0, nombre.as_ptr()) } as usize;
    let ventana = ventana as usize;
    if senal == 0 {
        return;
    }
    std::thread::spawn(move || {
        // SAFETY: el evento y la ventana viven lo que el proceso.
        unsafe {
            WaitForSingleObject(senal as _, INFINITE);
            PostMessageW(ventana as HWND, MENSAJE_SALIR, 0, 0);
        }
    });
}

unsafe extern "system" fn procesar(ventana: HWND, mensaje: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match mensaje {
        WM_TIMER => {
            con_agente(Agente::tic);
            0
        }
        MENSAJE_EVENTO => {
            con_agente(Agente::recoger_eventos);
            0
        }
        notificacion::MENSAJE_PULSADA => {
            trabajador::abrir(&[]);
            0
        }
        // WM_CLOSE: así lo pide Windows Installer cuando se instala una versión encima con el agente en marcha.
        MENSAJE_SALIR | WM_CLOSE => {
            con_agente(|a| a.salir(t!("cerrado por el instalador", "closed by the installer")));
            0
        }
        MENSAJE_ICONO => {
            match (l & 0xFFFF) as u32 {
                WM_CONTEXTMENU => {
                    let (x, y) = ((w & 0xFFFF) as i16 as i32, ((w >> 16) & 0xFFFF) as i16 as i32);
                    // El menú procesa mensajes mientras está abierto: el agente no se tiene ocupado mientras tanto.
                    if let Some(entradas) = con_agente(|a| a.menu())
                        && let Some(accion) = icono::mostrar_menu(ventana, x, y, &entradas)
                    {
                        con_agente(|a| a.hacer(accion));
                    }
                }
                WM_LBUTTONDBLCLK | NIN_BALLOONUSERCLICK => trabajador::abrir(&[]),
                _ => {}
            }
            0
        }
        _ if mensaje != 0 && mensaje == TASKBAR_CREATED.with(Cell::get) => {
            // El Explorador se ha reiniciado: hay que volver a poner el icono.
            con_agente(|a| a.icono.poner());
            0
        }
        // SAFETY: lo demás, como cualquier ventana.
        _ => unsafe { DefWindowProcW(ventana, mensaje, w, l) },
    }
}

impl Agente {
    fn nuevo(ventana: HWND) -> Self {
        Self {
            ventana,
            icono: Icono::nuevo(ventana),
            inicio: util::ahora(),
            canal: Canal::abrir(ventana),
            comprobacion: None,
            tareas: Vec::new(),
            siguiente_id: 1,
            texto_vivo: None,
            ocupado: None,
            app_mirada: false,
        }
    }

    // ------------------------------------------------------------------ Ciclo

    fn tic(&mut self) {
        self.recoger_eventos();
        // Por si alguno se ha cerrado sin llegar a conectarse a la tubería.
        self.tareas.retain_mut(|p| !p.ha_terminado());
        if self.comprobacion.as_mut().is_some_and(Proceso::ha_terminado) {
            self.comprobacion = None;
            self.texto_vivo = None;
        }
        if self.comprobacion.is_some() {
            return;
        }

        let ajustes = ajustes::leer();
        if ajustes.pausado {
            self.actualizar_texto();
            return;
        }

        // Jugando o a pantalla completa: se espera (se vuelve a mirar cada 30 s), sin ventanitas ni instaladores.
        if let Some(motivo) = ocupado::motivo() {
            if self.ocupado.is_none() {
                registro::escribir(&tf!("En espera: {motivo}", "Waiting: {motivo}"));
            }
            self.ocupado = Some(motivo);
            self.actualizar_texto();
            return;
        }
        if self.ocupado.take().is_some() {
            registro::escribir(t!("Fin de la espera: se sigue", "Done waiting: resuming"));
        }

        let estado = estado::leer();
        let ahora = util::ahora();
        let completa = ahora >= self.siguiente_comprobacion(&estado, ajustes.intervalo_minutos);
        let app = ahora >= self.siguiente_app(&estado);
        if completa || app {
            if app {
                self.app_mirada = true;
            }
            let mut argumentos = vec!["--comprobar"];
            argumentos.extend(completa.then_some("--completa"));
            argumentos.extend(app.then_some("--app"));
            self.lanzar_comprobacion(&argumentos);
        }
        self.actualizar_texto();
    }

    fn siguiente_comprobacion(&self, estado: &estado::Estado, intervalo_minutos: i64) -> i64 {
        let siguiente = estado
            .siguiente_comprobacion
            .or(estado.ultima_comprobacion.map(|u| u + intervalo_minutos * 60))
            .unwrap_or(0);
        siguiente.max(self.inicio + ESPERA_PRIMERA)
    }

    fn siguiente_app(&self, estado: &estado::Estado) -> i64 {
        if self.app_mirada { estado.siguiente_app.unwrap_or(0) } else { self.inicio + ESPERA_APP }
    }

    fn nuevo_id(&mut self) -> u32 {
        self.siguiente_id += 1;
        self.siguiente_id
    }

    fn lanzar_comprobacion(&mut self, argumentos: &[&str]) {
        let id = self.nuevo_id();
        match Proceso::lanzar(&trabajador::motor(), argumentos, id, &self.canal) {
            Ok(proceso) => {
                self.comprobacion = Some(proceso);
                self.texto_vivo = Some(t!("Buscando actualizaciones…", "Checking for updates…").to_owned());
            }
            Err(e) => {
                registro::escribir(&tf!(
                    "No se pudo lanzar la comprobación ({}): {e}",
                    "Could not start the check ({}): {e}",
                    argumentos.join(" ")
                ));
                self.avisar(t!(
                    "No se pudo buscar actualizaciones",
                    "Could not check for updates"
                ), &e.to_string(), true);
            }
        }
    }

    /// Lanza una tarea del motor (instalar el servicio) o de la ventana, que puede mandar avisos.
    fn lanzar_tarea(&mut self, exe: &std::path::Path, argumento: &str) {
        let id = self.nuevo_id();
        match Proceso::lanzar(exe, &[argumento], id, &self.canal) {
            Ok(proceso) => self.tareas.push(proceso),
            Err(e) => registro::escribir(&tf!(
                "No se pudo abrir WinGestor ({argumento}): {e}",
                "Could not open WinGestor ({argumento}): {e}"
            )),
        }
    }

    /// A la comprobación en marcha (si la hay) le pasa la orden; si no, la lanza con `argumentos`.
    fn ordenar_o_lanzar(&mut self, orden: &str, argumentos: &[&str]) {
        match &mut self.comprobacion {
            Some(proceso) => proceso.enviar(orden),
            None => self.lanzar_comprobacion(argumentos),
        }
    }

    fn recoger_eventos(&mut self) {
        for (id, evento) in self.canal.sacar() {
            let es_comprobacion = self.comprobacion.as_ref().is_some_and(|p| p.id == id);
            match evento {
                Evento::Estado(texto) if es_comprobacion => self.texto_vivo = Some(texto),
                Evento::Estado(_) => {}
                Evento::Aviso { titulo, texto, error } => self.avisar(&titulo, &texto, error),
                Evento::Terminado if es_comprobacion => {
                    if let Some(mut proceso) = self.comprobacion.take() {
                        proceso.esperar(Duration::from_secs(5));
                    }
                    self.texto_vivo = None;
                }
                Evento::Terminado => self.tareas.retain(|p| p.id != id),
            }
        }
        self.actualizar_texto();
    }

    /// Notificación de Windows si se puede (centro de notificaciones, como «WinGestor»); si no, globo del icono.
    fn avisar(&self, titulo: &str, texto: &str, error: bool) {
        if notificacion::disponibles() {
            match notificacion::mostrar(self.ventana, titulo, texto) {
                Ok(()) => return,
                Err(e) => registro::escribir(&tf!(
                    "No se pudo mostrar la notificación de Windows ({e}): se usa un globo",
                    "Could not show the Windows notification ({e}): using a balloon instead"
                )),
            }
        }
        self.icono.globo(titulo, texto, error);
    }

    fn texto_estado(&self, estado: &estado::Estado) -> String {
        if let Some(motivo) = self.ocupado {
            return tf!("En espera mientras {motivo}", "Waiting while {motivo}");
        }
        self.texto_vivo
            .clone()
            .or_else(|| estado.texto.clone())
            .unwrap_or_else(|| t!("Primera comprobación en 2 minutos", "First check in 2 minutes").to_owned())
    }

    fn actualizar_texto(&mut self) {
        let texto = if ajustes::leer().pausado {
            t!("WinGestor · en pausa", "WinGestor · paused").to_owned()
        } else {
            let estado = estado::leer();
            let ultima = estado.ultima_comprobacion.map_or_else(
                || t!("Sin comprobar aún", "Not checked yet").to_owned(),
                |u| tf!("Última comprobación: {}", "Last check: {}", util::hora_minuto(u)),
            );
            format!("WinGestor · {}\n{ultima}", self.texto_estado(&estado))
        };
        self.icono.fijar_texto(&texto);
    }

    fn salir(&mut self, motivo: &str) {
        // La comprobación en marcha se cierra también (como se cerraba el agente entero antes).
        if let Some(proceso) = &mut self.comprobacion {
            proceso.enviar("salir");
            proceso.esperar(Duration::from_secs(10));
        }
        registro::escribir(&tf!("Agente {motivo}", "Agent {motivo}"));
        self.icono.quitar();
        // SAFETY: la ventana es la de este agente.
        unsafe {
            KillTimer(self.ventana, TEMPORIZADOR);
            PostQuitMessage(0);
        }
    }

    // ------------------------------------------------------------------ Menú del icono

    fn menu(&self) -> Vec<Entrada<Accion>> {
        // Se puede haber cambiado desde la ventana.
        ajustes::fijar_idioma();
        let ajustes = ajustes::leer();
        let estado = estado::leer();
        let estado_texto = if ajustes.pausado { t!(
            "En pausa",
            "Paused"
        ).to_owned() } else { self.texto_estado(&estado) };

        let mut menu = vec![
            Entrada::texto(estado_texto, false),
            Entrada::Separador,
            Entrada::opcion(t!("Abrir WinGestor", "Open WinGestor"), Accion::Abrir),
            Entrada::opcion(t!("Buscar actualizaciones ahora", "Check for updates now"), Accion::BuscarAhora),
            Entrada::Separador,
            Entrada::Submenu {
                texto: t!("Aplicar automáticamente", "Apply automatically").to_owned(),
                hijos: [
                    (t!("Solo las seguras", "Safe updates only"), "SafeOnly"),
                    (t!("Todo menos versiones mayores", "Everything except major versions"), "AllButMajor"),
                    (t!("Todo (incluidas versiones mayores)", "Everything (including major versions)"), "Everything"),
                ]
                .into_iter()
                .map(|(texto, valor)| Entrada::casilla(texto, ajustes.aplicar == valor, Accion::Aplicar(texto, valor)))
                .collect(),
            },
            Entrada::Submenu {
                texto: t!("Comprobar cada", "Check every").to_owned(),
                hijos: [(t!(
                    "1 hora",
                    "1 hour"
                ), 60), (t!("6 horas", "6 hours"), 360), (t!("24 horas", "24 hours"), 1440)]
                    .into_iter()
                    .map(|(texto, minutos)| {
                        Entrada::casilla(texto, ajustes.intervalo_minutos == minutos, Accion::Intervalo(texto, minutos))
                    })
                    .collect(),
            },
            Entrada::casilla(t!(
                "Pausar actualizaciones automáticas",
                "Pause automatic updates"
            ), ajustes.pausado, Accion::Pausar),
            Entrada::casilla(t!(
                "Iniciar con Windows",
                "Start with Windows"
            ), ajustes::arranca_con_windows(), Accion::Arranque),
        ];

        let elegido = ajustes::idioma();
        menu.push(Entrada::Submenu {
            texto: t!("Idioma (Language)", "Language (Idioma)").to_owned(),
            hijos: [
                (t!("Automático (el de Windows)", "Automatic (same as Windows)"), None),
                ("Español", Some("es")),
                ("English", Some("en")),
            ]
            .into_iter()
            .map(|(texto, valor)| Entrada::casilla(texto, elegido.as_deref() == valor, Accion::Idioma(texto, valor)))
            .collect(),
        });

        if ajustes::servicio_instalado() {
            menu.push(Entrada::texto(t!(
                "Servicio de WinGestor instalado (todo el equipo sin UAC)",
                "WinGestor service installed (all-users programs without UAC)"
            ), true));
        } else if util::carpeta_programa().join("WinGestor.Servicio.msi").is_file() {
            menu.push(Entrada::opcion(
                t!(
                    "Instalar el servicio (actualizar todo el equipo sin UAC)…",
                    "Install the service (update all-users programs without UAC)…"
                ),
                Accion::InstalarServicio,
            ));
        }
        let ia = match ajustes.proveedor_ia.as_str() {
            "ClaudeCode" => Some("Claude Code"),
            "Anthropic" => Some(t!("API de Anthropic", "Anthropic API")),
            "OpenAiCompatible" => Some(t!("compatible con OpenAI", "OpenAI-compatible")),
            _ => None,
        };
        menu.push(Entrada::opcion(
            ia.map_or_else(|| t!(
                "Revisión con IA de las versiones mayores…",
                "AI review of major versions…"
            ).to_owned(), |p| tf!("Revisión con IA: {p}…", "AI review: {p}…")),
            Accion::AjustesIa,
        ));
        menu.push(Entrada::opcion(t!("Historial", "History"), Accion::Historial));

        menu.push(Entrada::Separador);
        menu.push(Entrada::texto(format!("WinGestor {VERSION}"), false));
        if let Some(version) = &estado.app_nueva {
            menu.push(Entrada::opcion(tf!(
                "Instalar WinGestor {version}",
                "Install WinGestor {version}"
            ), Accion::InstalarVersion));
        } else if estado.hay_repositorio {
            menu.push(Entrada::opcion(t!(
                "Buscar versión nueva de WinGestor",
                "Check for a new version of WinGestor"
            ), Accion::BuscarVersion));
        }
        menu.push(Entrada::casilla(
            t!("Actualizar WinGestor automáticamente", "Update WinGestor automatically"),
            ajustes.actualizar_app,
            Accion::ActualizarApp,
        ));
        menu.push(Entrada::casilla(
            t!("Consultar vulnerabilidades en OSV.dev (pip y npm)", "Check vulnerabilities on OSV.dev (pip and npm)"),
            ajustes.vulnerabilidades,
            Accion::Vulnerabilidades,
        ));
        menu.push(Entrada::Separador);
        menu.push(Entrada::opcion(t!("Salir", "Exit"), Accion::Salir));
        menu
    }

    fn hacer(&mut self, accion: Accion) {
        match accion {
            Accion::Abrir => trabajador::abrir(&[]),
            Accion::BuscarAhora => self.ordenar_o_lanzar("buscar", &["--comprobar", "--completa"]),
            Accion::Aplicar(texto, valor) => {
                ajustes::cambiar("AutoApply", Value::from(valor));
                self.anotar(texto);
            }
            Accion::Intervalo(texto, minutos) => {
                ajustes::cambiar("IntervalMinutes", Value::from(minutos));
                match &mut self.comprobacion {
                    Some(proceso) => proceso.enviar("intervalo"),
                    None => {
                        let ultima = estado::leer().ultima_comprobacion.unwrap_or_else(util::ahora);
                        estado::fijar_siguiente_comprobacion(ultima + minutos * 60);
                    }
                }
                self.anotar(texto);
            }
            Accion::Pausar => {
                ajustes::cambiar("Paused", Value::from(!ajustes::leer().pausado));
                self.anotar(t!("Pausar actualizaciones automáticas", "Pause automatic updates"));
            }
            Accion::Arranque => {
                ajustes::fijar_arranque(!ajustes::arranca_con_windows());
                self.anotar(t!("Iniciar con Windows", "Start with Windows"));
            }
            Accion::Idioma(texto, valor) => {
                ajustes::elegir_idioma(valor);
                self.anotar(texto);
            }
            Accion::InstalarServicio => self.lanzar_tarea(&trabajador::motor(), "--instalar-servicio"),
            Accion::AjustesIa => self.lanzar_tarea(&trabajador::wingestor(), "--ajustes-ia"),
            Accion::Historial => self.lanzar_tarea(&trabajador::wingestor(), "--historial"),
            Accion::InstalarVersion => {
                self.ordenar_o_lanzar("instalar-version", &["--comprobar", "--instalar-version"]);
            }
            Accion::BuscarVersion => self.ordenar_o_lanzar("buscar-version", &["--comprobar", "--buscar-version"]),
            Accion::ActualizarApp => {
                ajustes::cambiar("AutoUpdateApp", Value::from(!ajustes::leer().actualizar_app));
                self.anotar(t!("Actualizar WinGestor automáticamente", "Update WinGestor automatically"));
            }
            Accion::Vulnerabilidades => {
                ajustes::cambiar(ajustes::VULNERABILIDADES, Value::from(!ajustes::leer().vulnerabilidades));
                self.anotar(t!("Consultar vulnerabilidades en OSV.dev", "Check vulnerabilities on OSV.dev"));
            }
            Accion::Salir => self.salir(t!("cerrado por el usuario", "closed by the user")),
        }
    }

    /// Como el agente de siempre: cada cambio de configuración queda en el registro.
    fn anotar(&mut self, opcion: &str) {
        registro::escribir(&tf!("Configuración: {opcion}", "Settings: {opcion}"));
        self.actualizar_texto();
    }
}
