//! Ventanita en la esquina: aplicaciones abiertas con una actualización. Se pueden reiniciar ahora (se cierran, se
//! actualizan y se vuelven a abrir) o posponer. Con varias, una casilla por aplicación: solo se reinician las marcadas
//! y las demás se recuerdan en una hora. No roba el foco al aparecer. Ventana nativa de Windows.

use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    COLOR_WINDOW, CreateFontIndirectW, DT_CALCRECT, DT_NOPREFIX, DT_WORDBREAK, DeleteObject,
    DrawTextW, GetDC, GetSysColorBrush, HDC, HFONT, ReleaseDC, SelectObject, SetBkMode,
    TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, SystemParametersInfoForDpi};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::util::ancho;

/// Una aplicación por la que se pregunta.
pub struct Pregunta {
    pub nombre: String,
    pub version: String,
    pub destino: String,
    /// Otros programas que usan sus archivos y también hay que cerrar.
    pub vinculados: Vec<String>,
    /// Si el propio programa está abierto.
    pub el_mismo: bool,
}

/// Lo elegido: `posponer` None = reiniciar ahora las `marcadas` (índices en la lista de preguntas); las demás se
/// recuerdan en [`DESMARCADAS`]. Si no, cuánto posponer todas.
#[derive(Debug, Clone, PartialEq)]
pub struct Eleccion {
    pub posponer: Option<Duration>,
    pub marcadas: Vec<usize>,
}

/// Las aplicaciones desmarcadas al pulsar «Reiniciar», o cerrar con la X: dentro de una hora.
pub const DESMARCADAS: Duration = Duration::from_secs(3600);

/// Se pone a true para cerrar la ventanita desde fuera (el icono pide salir): cuenta como posponer.
pub static CERRAR: AtomicBool = AtomicBool::new(false);

const ID_AHORA: usize = 100;
fn posponer() -> [(usize, &'static str); 4] {
    [
        (101, t!("En 15 min", "In 15 min")),
        (102, t!("En 1 hora", "In 1 hour")),
        (103, t!("En 4 horas", "In 4 hours")),
        (104, t!("Mañana", "Tomorrow")),
    ]
}
const ID_CASILLA: usize = 200;
const TEMPORIZADOR: usize = 1;

fn nombres(lista: &[String]) -> String {
    match lista {
        [] => String::new(),
        [uno] => uno.clone(),
        [resto @ .., ultimo] => tf!("{} y {ultimo}", "{} and {ultimo}", resto.join(", ")),
    }
}

/// Programas que hay que cerrar para actualizar el paquete: él mismo (si está abierto) y los vinculados.
fn a_cerrar(p: &Pregunta) -> Vec<String> {
    let mut lista = if p.el_mismo || p.vinculados.is_empty() {
        vec![p.nombre.clone()]
    } else {
        Vec::new()
    };
    lista.extend(p.vinculados.iter().cloned());
    lista
}

/// Títulos y textos de la ventanita (sin Windows: se pueden probar).
pub fn textos(preguntas: &[Pregunta]) -> (String, String, Vec<String>) {
    if let [p] = preguntas {
        let cuerpo = if p.vinculados.is_empty() {
            tf!(
                "Versión {} → {}. Para instalarla hay que cerrar {} (también si está junto al \
                 reloj); se volverá a abrir sola al terminar. No se reinicia el equipo.",
                "Version {} → {}. To install it, {} must be closed (even if it is next to the \
                 clock); it will open again when finished. Your PC will not restart.",
                p.version,
                p.destino,
                p.nombre
            )
        } else {
            tf!(
                "Versión {} → {}. No se puede instalar mientras {} {} abiertos archivos de {}{}. \
                 Hay que cerrar {} (también si están junto al reloj); se volverán a abrir solos \
                 al terminar. No se reinicia el equipo.",
                "Version {} → {}. It cannot be installed while {} {} open files from {}{}. You \
                 need to close {} (even if they are next to the clock); they will open again when \
                 finished. Your PC will not restart.",
                p.version,
                p.destino,
                nombres(&p.vinculados),
                if p.vinculados.len() == 1 {
                    t!("tiene", "has")
                } else {
                    t!("tienen", "have")
                },
                p.nombre,
                if p.el_mismo {
                    tf!(" y {} está abierto", " and {} is open", p.nombre)
                } else {
                    String::new()
                },
                nombres(&a_cerrar(p))
            )
        };
        return (
            tf!("{} tiene una actualización", "{} has an update", p.nombre),
            cuerpo,
            Vec::new(),
        );
    }
    let casillas = preguntas
        .iter()
        .map(|p| {
            let mut t = format!("{}: {} → {}", p.nombre, p.version, p.destino);
            if !p.vinculados.is_empty() {
                t.push_str(&tf!(
                    " (cierra también {}, que usan sus archivos)",
                    " (also closes {}, which are using its files)",
                    nombres(&p.vinculados)
                ));
            }
            t
        })
        .collect();
    (
        tf!(
            "{} aplicaciones abiertas tienen actualizaciones",
            "{} open apps have updates",
            preguntas.len()
        ),
        t!(
            "Para instalarlas hay que cerrar las aplicaciones marcadas (también si están junto al \
             reloj); se volverán a abrir solas al terminar. Las desmarcadas se recordarán en 1 \
             hora. No se reinicia el equipo.",
            "To install them, the checked apps must be closed (even if they are next to the \
             clock); they will open again when finished. You will be reminded about the unchecked \
             ones in 1 hour. Your PC will not restart."
        )
        .to_owned(),
        casillas,
    )
}

/// Texto del botón principal según lo marcado.
pub fn texto_boton(preguntas: &[Pregunta], marcadas: &[usize]) -> String {
    match marcadas {
        [] => t!(
            "Marca alguna aplicación para reiniciarla",
            "Check an app to restart it"
        )
        .to_owned(),
        _ if marcadas.len() == preguntas.len() && preguntas.len() > 1 => t!(
            "Reiniciar las aplicaciones y actualizar",
            "Restart the apps and update"
        )
        .to_owned(),
        [i] => {
            let p = &preguntas[*i];
            if p.vinculados.is_empty() {
                tf!(
                    "Reiniciar {} y actualizar",
                    "Restart {} and update",
                    p.nombre
                )
            } else {
                tf!(
                    "Reiniciar {} y actualizar {}",
                    "Restart {} and update {}",
                    nombres(&a_cerrar(p)),
                    p.nombre
                )
            }
        }
        _ => tf!(
            "Reiniciar las {} aplicaciones marcadas y actualizar",
            "Restart the {} checked apps and update",
            marcadas.len()
        ),
    }
}

/// Hasta mañana a las 9:00.
fn hasta_manana() -> Duration {
    // SAFETY: GetLocalTime solo rellena la estructura.
    let hora = unsafe {
        let mut t = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
        t
    };
    let pasados =
        u64::from(hora.wHour) * 3600 + u64::from(hora.wMinute) * 60 + u64::from(hora.wSecond);
    Duration::from_secs(86_400 - pasados + 9 * 3600)
}

struct Estado {
    preguntas: Vec<Pregunta>,
    casillas: Vec<HWND>,
    boton: HWND,
    eleccion: Option<Eleccion>,
    fuentes: Vec<HFONT>,
}

impl Estado {
    fn marcadas(&self) -> Vec<usize> {
        if self.casillas.is_empty() {
            return (0..self.preguntas.len()).collect();
        }
        self.casillas
            .iter()
            .enumerate()
            // SAFETY: consulta del estado de una casilla propia.
            .filter(|(_, c)| unsafe { SendMessageW(**c, BM_GETCHECK, 0, 0) } == 1)
            .map(|(i, _)| i)
            .collect()
    }

    fn actualizar_boton(&self) {
        let marcadas = self.marcadas();
        // SAFETY: botón propio.
        unsafe {
            SetWindowTextW(
                self.boton,
                ancho(texto_boton(&self.preguntas, &marcadas)).as_ptr(),
            );
            windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow(
                self.boton,
                i32::from(!marcadas.is_empty()),
            );
        }
    }
}

/// Muestra la ventanita y espera la respuesta (bloquea el hilo; tiene su propio bucle de mensajes).
pub fn preguntar(preguntas: Vec<Pregunta>) -> Eleccion {
    CERRAR.store(false, Ordering::SeqCst);
    let (titulo, cuerpo, casillas) = textos(&preguntas);
    let estado = Box::into_raw(Box::new(Estado {
        boton: null_mut(),
        casillas: Vec::new(),
        eleccion: None,
        fuentes: Vec::new(),
        preguntas,
    }));
    // SAFETY: todo el uso de Win32 va en este hilo; `estado` vive hasta que se recupera al final.
    unsafe {
        let instancia = GetModuleHandleW(null());
        let clase = ancho("WinGestor.Pregunta");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(procedimiento),
            hInstance: instancia,
            hIcon: LoadIconW(instancia, 1 as _),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: GetSysColorBrush(COLOR_WINDOW),
            lpszClassName: clase.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc);

        let dpi = GetDpiForSystem();
        let e = |v: i32| v * dpi as i32 / 96;
        let mut metricas: NONCLIENTMETRICSW = std::mem::zeroed();
        metricas.cbSize = size_of::<NONCLIENTMETRICSW>() as u32;
        SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS,
            metricas.cbSize,
            (&mut metricas as *mut NONCLIENTMETRICSW).cast(),
            0,
            dpi,
        );
        let normal = CreateFontIndirectW(&metricas.lfMessageFont);
        let mut grande_lf = metricas.lfMessageFont;
        grande_lf.lfHeight = grande_lf.lfHeight * 4 / 3;
        grande_lf.lfWeight = 600;
        let grande = CreateFontIndirectW(&grande_lf);
        (*estado).fuentes = vec![normal, grande];

        let ancho_util = e(400);
        let margen = e(20);
        let dc = GetDC(null_mut());
        let alto = |texto: &str, fuente: HFONT, ancho_texto: i32| -> i32 {
            medir(dc, texto, fuente, ancho_texto)
        };

        // Disposición de arriba abajo (en píxeles de esta pantalla).
        let mut y = e(14);
        let alto_titulo = alto(&titulo, grande, ancho_util);
        let pos_titulo = y;
        y += alto_titulo + e(8);
        let mut pos_casillas = Vec::new();
        for c in &casillas {
            let h = alto(c, normal, ancho_util - e(24)).max(e(20));
            pos_casillas.push((y, h));
            y += h + e(4);
        }
        if !casillas.is_empty() {
            y += e(4);
        }
        let alto_cuerpo = alto(&cuerpo, normal, ancho_util);
        let pos_cuerpo = y;
        y += alto_cuerpo + e(16);
        let pos_boton = y;
        y += e(34) + e(14);
        let pos_recordar = y;
        y += e(20) + e(6);
        let pos_posponer = y;
        y += e(30) + e(20);
        ReleaseDC(null_mut(), dc);

        let mut marco = RECT {
            left: 0,
            top: 0,
            right: ancho_util + 2 * margen,
            bottom: y,
        };
        let estilo = WS_CAPTION | WS_SYSMENU;
        let estilo_ex = WS_EX_TOPMOST | WS_EX_DLGMODALFRAME;
        AdjustWindowRectEx(&mut marco, estilo, 0, estilo_ex);
        let (an, al) = (marco.right - marco.left, marco.bottom - marco.top);
        let mut area = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut area as *mut RECT).cast(), 0);

        let ventana = CreateWindowExW(
            estilo_ex,
            clase.as_ptr(),
            ancho(t!(
                "WinGestor · actualización pendiente",
                "WinGestor · update pending"
            ))
            .as_ptr(),
            estilo,
            area.right - an - e(16),
            area.bottom - al - e(16),
            an,
            al,
            null_mut(),
            null_mut(),
            instancia,
            estado.cast(),
        );
        if ventana.is_null() {
            let estado = Box::from_raw(estado);
            return Eleccion {
                posponer: Some(DESMARCADAS),
                marcadas: (0..estado.preguntas.len()).collect(),
            };
        }

        let control = |clase: &str,
                       texto: &str,
                       estilo: u32,
                       x: i32,
                       y: i32,
                       w: i32,
                       h: i32,
                       id: usize,
                       fuente: HFONT| {
            let c = CreateWindowExW(
                0,
                ancho(clase).as_ptr(),
                ancho(texto).as_ptr(),
                WS_CHILD | WS_VISIBLE | estilo,
                x,
                y,
                w,
                h,
                ventana,
                id as _,
                instancia,
                null(),
            );
            SendMessageW(c, WM_SETFONT, fuente as WPARAM, 1);
            c
        };
        const SS_NOPREFIX: u32 = 0x80;
        control(
            "STATIC",
            &titulo,
            SS_NOPREFIX,
            margen,
            pos_titulo,
            ancho_util,
            alto_titulo,
            0,
            grande,
        );
        for (i, (texto, (cy, h))) in casillas.iter().zip(&pos_casillas).enumerate() {
            let c = control(
                "BUTTON",
                texto,
                (BS_AUTOCHECKBOX | BS_MULTILINE) as u32 | WS_TABSTOP,
                margen,
                *cy,
                ancho_util,
                *h,
                ID_CASILLA + i,
                normal,
            );
            SendMessageW(c, BM_SETCHECK, 1, 0);
            (*estado).casillas.push(c);
        }
        control(
            "STATIC",
            &cuerpo,
            SS_NOPREFIX,
            margen,
            pos_cuerpo,
            ancho_util,
            alto_cuerpo,
            0,
            normal,
        );
        (*estado).boton = control(
            "BUTTON",
            "",
            BS_DEFPUSHBUTTON as u32 | WS_TABSTOP,
            margen,
            pos_boton,
            ancho_util,
            e(34),
            ID_AHORA,
            normal,
        );
        (*estado).actualizar_boton();
        control(
            "STATIC",
            t!("O recordármelo:", "Or remind me:"),
            SS_NOPREFIX,
            margen,
            pos_recordar,
            ancho_util,
            e(20),
            0,
            normal,
        );
        let hueco = e(6);
        let ancho_boton = (ancho_util - 3 * hueco) / 4;
        for (n, (id, texto)) in posponer().iter().enumerate() {
            control(
                "BUTTON",
                texto,
                BS_PUSHBUTTON as u32 | WS_TABSTOP,
                margen + n as i32 * (ancho_boton + hueco),
                pos_posponer,
                ancho_boton,
                e(30),
                *id,
                normal,
            );
        }

        // Sin robar el foco: aparece encima, pero sigues escribiendo donde estabas.
        ShowWindow(ventana, SW_SHOWNOACTIVATE);
        SetTimer(ventana, TEMPORIZADOR, 500, None);

        let mut mensaje: MSG = std::mem::zeroed();
        while IsWindow(ventana) != 0 && GetMessageW(&mut mensaje, null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(ventana, &mensaje) == 0 {
                TranslateMessage(&mensaje);
                DispatchMessageW(&mensaje);
            }
        }

        let estado = Box::from_raw(estado);
        for f in &estado.fuentes {
            DeleteObject(*f as _);
        }
        estado.eleccion.clone().unwrap_or(Eleccion {
            posponer: Some(DESMARCADAS),
            marcadas: Vec::new(),
        })
    }
}

/// Alto que ocupa un texto con saltos de línea en un ancho dado.
fn medir(dc: HDC, texto: &str, fuente: HFONT, ancho_texto: i32) -> i32 {
    let mut caja = RECT {
        left: 0,
        top: 0,
        right: ancho_texto,
        bottom: 0,
    };
    let mut t: Vec<u16> = texto.encode_utf16().collect();
    // SAFETY: contexto de pantalla y fuente válidos; el texto lleva su largo.
    unsafe {
        let antes = SelectObject(dc, fuente as _);
        DrawTextW(
            dc,
            t.as_mut_ptr(),
            t.len() as i32,
            &mut caja,
            DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX,
        );
        SelectObject(dc, antes);
    }
    caja.bottom - caja.top
}

unsafe extern "system" fn procedimiento(
    ventana: HWND,
    mensaje: u32,
    w: WPARAM,
    l: LPARAM,
) -> LRESULT {
    // SAFETY: GWLP_USERDATA guarda el Estado de `preguntar`, que vive mientras la ventana exista.
    unsafe {
        if mensaje == WM_NCCREATE {
            let creacion = &*(l as *const CREATESTRUCTW);
            SetWindowLongPtrW(ventana, GWLP_USERDATA, creacion.lpCreateParams as isize);
        }
        let estado = GetWindowLongPtrW(ventana, GWLP_USERDATA) as *mut Estado;
        match mensaje {
            WM_COMMAND if !estado.is_null() => {
                let id = w & 0xFFFF;
                let estado = &mut *estado;
                if id == ID_AHORA {
                    let marcadas = estado.marcadas();
                    if !marcadas.is_empty() {
                        estado.eleccion = Some(Eleccion {
                            posponer: None,
                            marcadas,
                        });
                        DestroyWindow(ventana);
                    }
                } else if let Some(n) = posponer().iter().position(|(i, _)| *i == id) {
                    let espera = match n {
                        0 => Duration::from_secs(15 * 60),
                        1 => Duration::from_secs(3600),
                        2 => Duration::from_secs(4 * 3600),
                        _ => hasta_manana(),
                    };
                    estado.eleccion = Some(Eleccion {
                        posponer: Some(espera),
                        marcadas: Vec::new(),
                    });
                    DestroyWindow(ventana);
                } else if id >= ID_CASILLA {
                    estado.actualizar_boton();
                }
                0
            }
            WM_TIMER => {
                if CERRAR.load(Ordering::SeqCst) {
                    DestroyWindow(ventana);
                }
                0
            }
            // Fondo de los textos y las casillas igual que el de la ventana.
            WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
                SetBkMode(w as HDC, TRANSPARENT as i32);
                GetSysColorBrush(COLOR_WINDOW) as LRESULT
            }
            // Cerrar con la X equivale a «recuérdamelo en una hora».
            WM_CLOSE => {
                DestroyWindow(ventana);
                0
            }
            WM_DESTROY => {
                KillTimer(ventana, TEMPORIZADOR);
                0
            }
            _ => DefWindowProcW(ventana, mensaje, w, l),
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn p(nombre: &str, vinculados: &[&str], el_mismo: bool) -> Pregunta {
        Pregunta {
            nombre: nombre.into(),
            version: "1.0".into(),
            destino: "2.0".into(),
            vinculados: vinculados.iter().map(|v| (*v).to_owned()).collect(),
            el_mismo,
        }
    }

    #[test]
    fn una_aplicacion() {
        let (titulo, cuerpo, casillas) = textos(&[p("Firefox", &[], true)]);
        assert_eq!(titulo, "Firefox tiene una actualización");
        assert!(cuerpo.starts_with("Versión 1.0 → 2.0. Para instalarla hay que cerrar Firefox"));
        assert!(casillas.is_empty());
        assert_eq!(
            texto_boton(&[p("Firefox", &[], true)], &[0]),
            "Reiniciar Firefox y actualizar"
        );
    }

    #[test]
    fn con_vinculados() {
        let obs = [p("OBS Studio", &["Slack", "Ollama"], false)];
        let (_, cuerpo, _) = textos(&obs);
        assert!(cuerpo.contains("mientras Slack y Ollama tienen abiertos archivos de OBS Studio."));
        assert!(cuerpo.contains("Hay que cerrar Slack y Ollama"));
        assert_eq!(
            texto_boton(&obs, &[0]),
            "Reiniciar Slack y Ollama y actualizar OBS Studio"
        );
    }

    #[test]
    fn en_ingles() {
        crate::idioma::en_ingles(|| {
            let obs = [p("OBS Studio", &["Slack", "Ollama"], true)];
            let (titulo, cuerpo, _) = textos(&obs);
            assert_eq!(titulo, "OBS Studio has an update");
            assert!(cuerpo.contains(
                "while Slack and Ollama have open files from OBS Studio and OBS Studio is open. You need to close OBS \
                 Studio, Slack and Ollama ("
            ));
            assert_eq!(
                texto_boton(&obs, &[0]),
                "Restart OBS Studio, Slack and Ollama and update OBS Studio"
            );
        });
    }

    #[test]
    fn varias() {
        let lista = [p("A", &[], true), p("B", &["C"], true), p("D", &[], true)];
        let (titulo, _, casillas) = textos(&lista);
        assert_eq!(titulo, "3 aplicaciones abiertas tienen actualizaciones");
        assert_eq!(
            casillas[1],
            "B: 1.0 → 2.0 (cierra también C, que usan sus archivos)"
        );
        assert_eq!(
            texto_boton(&lista, &[0, 1, 2]),
            "Reiniciar las aplicaciones y actualizar"
        );
        assert_eq!(
            texto_boton(&lista, &[0, 2]),
            "Reiniciar las 2 aplicaciones marcadas y actualizar"
        );
        assert_eq!(
            texto_boton(&lista, &[]),
            "Marca alguna aplicación para reiniciarla"
        );
    }

    #[test]
    fn manana_a_las_nueve() {
        let espera = hasta_manana();
        assert!(espera > Duration::from_secs(9 * 3600) && espera <= Duration::from_secs(33 * 3600));
    }
}
