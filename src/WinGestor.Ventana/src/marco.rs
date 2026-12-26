//! El marco común de todas las ventanas de WinGestor: barra de título, controles (botones, cuadros de texto, casillas,
//! desplegables, tablas), preguntas, ratón y teclado. Cada ventana es una [`Vista`]. En cada pintada se apuntan las
//! partes que se pueden pulsar ([`Marco::partes`]); el ratón, el tabulador y la accesibilidad trabajan sobre esa lista.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR, Result, w};

use crate::accesible;
use crate::campo::Campo;
use crate::lienzo::{Caja, Lado, Letra, Letras, Lienzo, pcwstr};
use crate::recado::{Envio, Pregunta, Recado, Respuesta, WM_RECADO};
use crate::tabla::{ALTO_FILA, Tabla};
use crate::tema::{BLANCO, Color, FILO_CLARO, FILO_OSCURO, ROJO_CERRAR, TRANSPARENTE, Tema, suave};
use crate::util::ancho;

/// Hay que avisar a UI Automation de que ha cambiado el foco.
pub const WM_FOCO: u32 = WM_APP + 2;
/// Se ha pulsado algo desde fuera (accesibilidad): [`Marco::pulsar_luego`].
const WM_PULSAR: u32 = WM_APP + 3;

const T_GIRO: usize = 1;
const T_PARPADEO: usize = 2;
const T_AVISO: usize = 3;

pub const ALTO_TITULO: f32 = 48.0;
pub const CHEVRON: &str = "\u{f2a4}";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Accion {
    Recargar,
    Historial,
    Revisar,
    Ajustes,
    ActualizarSeleccion,
    ActualizarTodo,
    Anterior,
    Desinstalar,
    Ignorar,
    NoIgnorar,
    GuardarLista,
    AbrirLista,
    Buscar,
    Instalar,
    ActualizarApp,
    RestaurarAgente,
    QuitarAgente,
    AbrirArchivo,
    Probar,
    Guardar,
    Cancelar,
    Mas,
    Menos,
    InstalarFaltan,
    Atras,
    Siguiente,
}

impl Accion {
    pub fn icono(self) -> Option<&'static str> {
        Some(match self {
            Self::Recargar => "\u{f191}",
            Self::Historial => "\u{f47f}",
            Self::Revisar => "\u{eb34}",
            Self::Ajustes => "\u{f6aa}",
            Self::ActualizarSeleccion => "\u{f1a5}",
            Self::ActualizarTodo => "\u{e0a3}",
            Self::Anterior => "\u{f19a}",
            Self::Desinstalar => "\u{f34d}",
            Self::Ignorar => "\u{f119}",
            Self::NoIgnorar => "\u{f115}",
            Self::GuardarLista => "\u{f680}",
            Self::AbrirLista => "\u{f42f}",
            Self::Buscar => "\u{f690}",
            Self::Instalar | Self::ActualizarApp | Self::InstalarFaltan => "\u{f151}",
            Self::RestaurarAgente => "\u{f1a0}",
            Self::AbrirArchivo => ICONO_DOCUMENTO,
            Self::Probar => ICONO_ENCHUFE,
            _ => return None,
        })
    }

    pub fn nombre(self) -> &'static str {
        match self {
            Self::Recargar => t!("Recargar", "Reload"),
            Self::Historial => t!("Historial", "History"),
            Self::Revisar => t!("Revisar con IA", "Review with AI"),
            Self::Ajustes => t!("Configurar la IA", "AI settings"),
            Self::ActualizarSeleccion => t!("Actualizar selección", "Update selected"),
            Self::ActualizarTodo => t!("Actualizar todo", "Update all"),
            Self::Anterior => t!("Versión anterior", "Previous version"),
            Self::Desinstalar => t!("Desinstalar", "Uninstall"),
            Self::Ignorar => t!("Ignorar", "Ignore"),
            Self::NoIgnorar => t!("Dejar de ignorar", "Stop ignoring"),
            Self::GuardarLista => t!("Guardar mi lista", "Save my list"),
            Self::AbrirLista => t!("Abrir una lista", "Open a list"),
            Self::Buscar => t!("Buscar", "Search"),
            Self::Instalar => t!("Instalar", "Install"),
            Self::ActualizarApp => t!("Actualizar WinGestor", "Update WinGestor"),
            Self::RestaurarAgente => t!("Volver a ponerlo", "Put it back"),
            Self::QuitarAgente => t!("Ya no lo quiero", "I no longer want it"),
            Self::AbrirArchivo => t!("Abrir el archivo", "Open the file"),
            Self::Probar => t!("Probar", "Test"),
            Self::Guardar => t!("Guardar", "Save"),
            Self::Cancelar => t!("Cancelar", "Cancel"),
            Self::Mas => t!("Más", "More"),
            Self::Menos => t!("Menos", "Less"),
            Self::InstalarFaltan => t!("Instalar lo que falta", "Install what's missing"),
            Self::Atras => t!("Atrás", "Back"),
            Self::Siguiente => t!("Siguiente", "Next"),
        }
    }
}

/// `DocumentText24` y `PlugConnected24` de Fluent System Icons.
const ICONO_DOCUMENTO: &str = "\u{e558}";
const ICONO_ENCHUFE: &str = "\u{e99a}";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Zona {
    Minimizar,
    Maximizar,
    Cerrar,
    Pestana(usize),
    Campo(usize),
    /// Un desplegable y, cuando está abierto, sus opciones.
    Lista(usize),
    Opcion(usize),
    /// Todo lo de detrás de un desplegable o de una pregunta.
    Fuera,
    Casilla(usize),
    Boton(Accion),
    Cabecera(usize),
    /// Entre una columna y la siguiente: se arrastra para cambiar el ancho.
    Borde(usize),
    Tabla,
    Fila(usize),
    Barra,
    Estado,
    /// Un texto que solo se lee.
    Aviso(usize),
    Dialogo(usize),
}

impl Zona {
    pub fn con_tabulador(self) -> bool {
        matches!(
            self,
            Self::Pestana(_)
                | Self::Campo(_)
                | Self::Lista(_)
                | Self::Casilla(_)
                | Self::Boton(_)
                | Self::Tabla
                | Self::Dialogo(_)
        )
    }
}

/// Algo que se puede pulsar, con lo que necesita un lector de pantalla.
pub struct Parte {
    pub caja: Caja,
    /// Lo que se ve de la caja (puede estar medio escondida por el desplazamiento).
    vista: Caja,
    pub zona: Zona,
    pub activa: bool,
    pub nombre: String,
}

#[derive(Default)]
pub struct Cuadro {
    pub campo: Campo,
    pub nombre: &'static str,
    pub indicacion: String,
    pub icono: Option<&'static str>,
    /// Una clave: se ven puntos y no se puede copiar.
    pub secreto: bool,
    /// Solo cifras.
    pub numero: bool,
}

impl Cuadro {
    fn a_la_vista(&self) -> String {
        if self.secreto {
            "•".repeat(self.campo.texto().chars().count())
        } else {
            self.campo.texto()
        }
    }

    fn utf16(&self, posicion: usize) -> u32 {
        if self.secreto {
            posicion as u32
        } else {
            self.campo.utf16(posicion)
        }
    }

    fn desde_utf16(&self, posicion: u32) -> usize {
        if self.secreto {
            posicion as usize
        } else {
            self.campo.desde_utf16(posicion)
        }
    }

    pub fn poner(&mut self, texto: &str) {
        self.campo.todo();
        self.campo.insertar(texto);
    }
}

#[derive(Default)]
pub struct Lista {
    pub nombre: &'static str,
    pub opciones: Vec<&'static str>,
    pub elegida: usize,
}

struct Dialogo {
    pregunta: Pregunta,
    respuesta: Sender<Respuesta>,
    desplazado: f32,
    maximo: f32,
}

impl Dialogo {
    fn botones(&self) -> Vec<(String, Respuesta)> {
        let p = &self.pregunta;
        [
            (p.principal.clone(), Respuesta::Principal),
            (p.secundaria.clone(), Respuesta::Secundaria),
            (Some(p.cerrar.clone()), Respuesta::Cerrar),
        ]
        .into_iter()
        .filter_map(|(t, r)| Some((t?, r)))
        .collect()
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Estilo {
    Normal,
    Principal,
    Peligro,
}

/// Lo propio de cada ventana.
pub trait Vista {
    fn dibujar(&mut self, m: &mut Marco, l: &Lienzo);
    /// Se ha pulsado un botón.
    fn activar(&mut self, m: &mut Marco, a: Accion);
    /// Ha cambiado el texto de un cuadro, una casilla, un desplegable, la pestaña o el orden de una tabla.
    fn cambiado(&mut self, _m: &mut Marco, _z: Zona) {}
    /// Entrar en un cuadro de texto.
    fn entrar(&mut self, _m: &mut Marco, _campo: usize) {}
    fn recado(&mut self, _m: &mut Marco, _r: Recado) {}
    /// Lo que se explica al dejar el ratón encima.
    fn explicar(&self, _m: &Marco, _z: Zona) -> Option<String> {
        None
    }
    fn celda(&self, _tabla: usize, _elemento: usize, _columna: usize) -> String {
        String::new()
    }
    /// La rueda, fuera de una tabla. El foco puede haber quedado fuera de la vista: `Some(zona)` pide enseñarla.
    fn desplazar(&mut self, _m: &mut Marco, _cuanto: f32) {}
}

pub struct Marco {
    pub ventana: HWND,
    /// La ventana que la ha abierto, si esta la bloquea mientras está abierta.
    bloqueada: Option<HWND>,
    icono_grande: HICON,
    pub titulo: String,
    escala: f32,
    /// Tamaño del interior, sin escala.
    pub an: f32,
    pub al: f32,
    minimo: (f32, f32),
    /// No se puede cambiar de tamaño ni minimizar.
    fija: bool,
    /// Alto que pide la vista (las ventanas que se ajustan a su contenido).
    pub alto_pedido: Option<f32>,
    pub letras: Rc<Letras>,
    lienzo: Option<Lienzo>,
    pub tema: Tema,
    /// Windows pone el fondo (Windows 11 22H2 o posterior).
    mica: bool,

    recados: Receiver<Recado>,
    pub envio: Envio,

    pub pestana: usize,
    pub campos: Vec<Cuadro>,
    pub listas: Vec<Lista>,
    pub casillas: Vec<bool>,
    pub tablas: Vec<Tabla>,
    /// La tabla que se ve.
    pub tabla: usize,
    desplegada: Option<usize>,
    dialogo: Option<Dialogo>,

    pub partes: Vec<Parte>,
    /// Lo que se ha pulsado desde fuera y aún no se ha atendido.
    pendiente: Option<Zona>,
    /// Lo que se dibuja ahora solo se ve (y se pulsa) dentro de esta caja.
    pub recorte: Option<Caja>,
    pub foco: Zona,
    foco_antes: Zona,
    /// El recuadro del foco solo se ve si se usa el teclado.
    con_teclado: bool,
    encima: Option<Zona>,
    pulsada: Option<Zona>,
    raton: (f32, f32),
    siguiendo: bool,
    arrastre: f32,
    parpadeo: bool,
    /// Hay algo girando («trabajando») en la ventana.
    girando: bool,
    giro: f32,
    aviso: Option<String>,
}

pub struct Abierta {
    pub marco: Marco,
    pub vista: Box<dyn Vista>,
}

fn tecla(v: VIRTUAL_KEY) -> bool {
    // SAFETY: consulta del estado del teclado.
    unsafe { GetKeyState(i32::from(v.0)) < 0 }
}

fn interseccion(a: Caja, b: Caja) -> Caja {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    Caja::new(
        x,
        y,
        (a.derecha().min(b.derecha()) - x).max(0.0),
        (a.abajo().min(b.abajo()) - y).max(0.0),
    )
}

// ───────────────────────────── Dibujo ─────────────────────────────

impl Marco {
    pub fn repintar(&self) {
        // SAFETY: ventana propia.
        let _ = unsafe { InvalidateRect(Some(self.ventana), None, false) };
    }

    pub fn cerrar(&self) {
        // SAFETY: se manda a la cola: se atiende cuando este mensaje haya terminado.
        let _ = unsafe { PostMessageW(Some(self.ventana), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }

    /// Un texto que solo se lee: cada uno lleva su número.
    pub fn aviso(&mut self, caja: Caja, texto: &str) {
        let n = self.partes.iter().filter(|p| matches!(p.zona, Zona::Aviso(_))).count();
        self.zona(caja, Zona::Aviso(n), true, texto);
    }

    pub fn zona(&mut self, caja: Caja, zona: Zona, activa: bool, nombre: &str) {
        self.partes.push(Parte {
            caja,
            vista: self.recorte.map_or(caja, |r| interseccion(caja, r)),
            zona,
            activa,
            nombre: nombre.to_owned(),
        });
    }

    pub fn sobre(&self, z: Zona) -> bool {
        self.encima == Some(z) && self.pulsada.is_none_or(|p| p == z)
    }

    fn apretada(&self, z: Zona) -> bool {
        self.pulsada == Some(z) && self.encima == Some(z)
    }

    pub fn texto(&self, l: &Lienzo, texto: &str, c: Caja, letra: Letra, color: Color) {
        l.texto(&self.letras, texto, c, letra, color, Lado::Izquierda);
    }

    /// Texto en varias líneas; devuelve su alto.
    #[allow(clippy::too_many_arguments)]
    pub fn parrafo(&self, l: &Lienzo, texto: &str, x: f32, y: f32, an: f32, letra: Letra, color: Color) -> f32 {
        let al = self.letras.medir(texto, letra, an).1;
        self.texto(l, texto, Caja::new(x, y, an, al + 4.0), letra, color);
        al
    }

    fn barra_titulo(&mut self, l: &Lienzo) {
        let t = self.tema;
        l.logo(Caja::new(16.0, 16.0, 16.0, 16.0));
        let titulo = self.titulo.clone();
        self.texto(l, &titulo, Caja::new(48.0, 14.0, 300.0, 20.0), Letra::Titulo, t.texto);
        let todos = [
            (Zona::Minimizar, t!("Minimizar", "Minimize")),
            (Zona::Maximizar, t!("Maximizar", "Maximize")),
            (Zona::Cerrar, t!("Cerrar", "Close")),
        ];
        let botones = if self.fija { &todos[2..] } else { &todos[..] };
        for (i, (z, nombre)) in botones.iter().rev().enumerate() {
            let z = *z;
            let c = Caja::new(self.an - 44.0 * (i + 1) as f32, 0.0, 44.0, 30.0);
            self.zona(c, z, true, nombre);
            let mut color = t.texto;
            if self.sobre(z) {
                let rojo = z == Zona::Cerrar;
                let apagado = if self.apretada(z) { 0.8 } else { 1.0 };
                l.relleno(c, 0.0, suave(if rojo { ROJO_CERRAR } else { t.sutil }, apagado));
                if rojo {
                    color = BLANCO;
                }
            }
            let (x, y) = (c.x + 22.0, 15.5);
            match z {
                Zona::Minimizar => l.linea((x - 5.0, y), (x + 5.0, y), color, 1.0),
                Zona::Maximizar => {
                    // SAFETY: consulta de una ventana propia.
                    if unsafe { IsZoomed(self.ventana) }.as_bool() {
                        l.borde(Caja::new(x - 5.0, y - 3.0, 8.0, 8.0), 1.5, color, 1.0);
                        l.linea((x - 2.5, y - 4.5), (x + 3.0, y - 4.5), color, 1.0);
                        l.linea((x + 4.5, y - 3.0), (x + 4.5, y + 2.5), color, 1.0);
                    } else {
                        l.borde(Caja::new(x - 5.0, y - 5.0, 10.0, 10.0), 1.5, color, 1.0);
                    }
                }
                _ => {
                    l.linea((x - 5.0, y - 5.0), (x + 5.0, y + 5.0), color, 1.0);
                    l.linea((x - 5.0, y + 5.0), (x + 5.0, y - 5.0), color, 1.0);
                }
            }
        }
    }

    pub fn pestanas(&mut self, l: &Lienzo, y: f32, nombres: &[&str]) {
        let t = self.tema;
        let letras = self.letras.clone();
        let mut x = 8.0;
        l.linea((8.0, y + 36.5), (self.an - 8.0, y + 36.5), t.linea, 1.0);
        for (i, nombre) in nombres.iter().enumerate() {
            let c = Caja::new(x, y, letras.ancho(nombre, Letra::Normal).ceil() + 14.0, 36.0);
            let z = Zona::Pestana(i);
            self.zona(c, z, true, nombre);
            if self.pestana == i {
                // Redondeada solo por arriba: lo de abajo queda fuera del recorte.
                l.recortado(Caja::new(c.x, c.y, c.an, 37.0), || {
                    let larga = Caja { al: 60.0, ..c };
                    l.relleno(larga, 8.0, t.pestana);
                    l.borde(larga, 8.0, t.linea, 1.0);
                });
            }
            let color = if self.pestana == i || self.sobre(z) {
                t.texto
            } else {
                suave(t.texto, 0.95)
            };
            l.texto(&letras, nombre, c, Letra::Normal, color, Lado::Centro);
            self.foco_en(l, z, c, 6.0);
            x = c.derecha();
        }
    }

    /// Recuadro de la zona que tiene el foco del teclado.
    fn foco_en(&self, l: &Lienzo, z: Zona, c: Caja, radio: f32) {
        if self.con_teclado && self.foco == z {
            l.borde(c.dentro(-2.0, -2.0), radio + 2.0, self.tema.texto, 2.0);
        }
    }

    pub fn ancho_boton(&self, a: Accion, texto: &str) -> f32 {
        let hueco = if a.icono().is_some() { 47.0 } else { 24.0 };
        (hueco + self.letras.ancho(texto, Letra::Normal)).round()
    }

    /// Un botón con su icono y su texto; devuelve dónde acaba.
    pub fn boton(&mut self, l: &Lienzo, x: f32, y: f32, a: Accion, estilo: Estilo, activa: bool) -> f32 {
        self.boton_con(l, x, y, a, a.nombre(), estilo, activa)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn boton_con(
        &mut self,
        l: &Lienzo,
        x: f32,
        y: f32,
        a: Accion,
        texto: &str,
        estilo: Estilo,
        activa: bool,
    ) -> f32 {
        let letras = self.letras.clone();
        let c = Caja::new(x, y, self.ancho_boton(a, texto), 32.0);
        let z = Zona::Boton(a);
        self.zona(c, z, activa, texto);
        let color = self.fondo_boton(l, c, z, activa, estilo);
        if let Some(icono) = a.icono() {
            let sitio = Caja::new(c.x + 9.0, c.y, 20.0, c.al);
            l.texto(&letras, icono, sitio, Letra::Icono, color, Lado::Centro);
            let sitio = Caja::new(c.x + 34.0, c.y - 1.0, c.an - 34.0, c.al);
            l.texto(&letras, texto, sitio, Letra::Normal, color, Lado::Izquierda);
        } else {
            let sitio = Caja { y: c.y - 1.0, ..c };
            l.texto(&letras, texto, sitio, Letra::Normal, color, Lado::Centro);
        }
        c.derecha()
    }

    /// Un botón con solo su icono (el nombre sale al dejar el ratón encima); devuelve dónde acaba.
    pub fn boton_icono(&mut self, l: &Lienzo, x: f32, y: f32, a: Accion, estilo: Estilo, activa: bool) -> f32 {
        let c = Caja::new(x, y + 2.0, 38.0, 28.0);
        let z = Zona::Boton(a);
        self.zona(c, z, activa, a.nombre());
        let color = self.fondo_boton(l, c, z, activa, estilo);
        let sitio = Caja::new(c.x + 9.0, c.y, 20.0, c.al);
        l.texto(&self.letras, a.icono().unwrap_or_default(), sitio, Letra::Icono, color, Lado::Centro);
        c.derecha()
    }

    /// Fondo y borde de un botón; devuelve el color de su texto.
    fn fondo_boton(&self, l: &Lienzo, c: Caja, z: Zona, activa: bool, estilo: Estilo) -> Color {
        let t = self.tema;
        let (encima, apretada) = (activa && self.sobre(z), activa && self.apretada(z));
        let color = if estilo != Estilo::Normal && activa {
            let base = if estilo == Estilo::Principal {
                t.enfasis
            } else {
                t.peligro
            };
            let opacidad = if apretada {
                0.8
            } else if encima {
                0.9
            } else {
                1.0
            };
            l.relleno(c, 4.0, suave(base, opacidad));
            if !apretada {
                let filo = |y: f32, color| l.linea((c.x + 3.0, y), (c.derecha() - 3.0, y), color, 1.0);
                filo(c.y + 0.5, FILO_CLARO);
                filo(c.abajo() - 0.5, FILO_OSCURO);
            }
            if estilo == Estilo::Principal {
                t.sobre_enfasis
            } else {
                BLANCO
            }
        } else {
            let fondo = match (activa, apretada, encima) {
                (false, ..) => t.control_no,
                (_, true, _) => t.control_pulsado,
                (_, _, true) => t.control_encima,
                _ => t.control,
            };
            // El relleno, por dentro del borde: si no, el borde queda más claro.
            l.relleno(c.dentro(1.0, 1.0), 3.0, fondo);
            l.borde(c, 4.0, t.borde, 1.0);
            if activa && !apretada {
                let y = c.abajo() - 0.5;
                l.linea((c.x + 3.0, y), (c.derecha() - 3.0, y), t.borde_abajo, 1.0);
            }
            if !activa {
                t.texto_no
            } else if apretada {
                t.texto2
            } else {
                t.texto
            }
        };
        self.foco_en(l, z, c, 4.0);
        color
    }

    /// Un desplegable cerrado (abierto, sus opciones se dibujan encima de todo al final).
    pub fn lista(&mut self, l: &Lienzo, c: Caja, i: usize) {
        let z = Zona::Lista(i);
        let nombre = self.listas[i].nombre;
        self.zona(c, z, true, nombre);
        self.fondo_boton(l, c, z, true, Estilo::Normal);
        let elegida = self.listas[i].opciones[self.listas[i].elegida];
        let sitio = Caja::new(c.x + 11.0, c.y, c.an - 40.0, c.al);
        self.texto(l, elegida, sitio, Letra::Normal, self.tema.texto);
        let sitio = Caja::new(c.derecha() - 27.0, c.y, 20.0, c.al);
        l.texto(&self.letras, CHEVRON, sitio, Letra::IconoPequeno, self.tema.texto3, Lado::Centro);
    }

    /// El interruptor con su texto; devuelve dónde acaba.
    pub fn interruptor(&mut self, l: &Lienzo, x: f32, y: f32, i: usize, texto: &str) -> f32 {
        let t = self.tema;
        let c = Caja::new(x, y, 48.0 + self.letras.ancho(texto, Letra::Normal).ceil(), 20.0);
        let z = Zona::Casilla(i);
        self.zona(c, z, true, texto);
        let pista = Caja::new(c.x, c.y, 40.0, 20.0);
        let radio = if self.sobre(z) { 7.0 } else { 6.0 };
        if self.casillas[i] {
            l.relleno(pista, 10.0, t.enfasis);
            l.circulo(pista.derecha() - 10.0, pista.y + 10.0, radio, t.sobre_enfasis);
        } else {
            l.relleno(pista, 10.0, t.sutil_pulsado);
            l.borde(pista, 10.0, t.borde_fuerte, 1.0);
            l.circulo(pista.x + 10.0, pista.y + 10.0, radio, t.texto2);
        }
        self.texto(l, texto, Caja::new(c.x + 48.0, c.y, c.an, c.al), Letra::Normal, t.texto);
        self.foco_en(l, z, c, 4.0);
        c.derecha()
    }

    /// Una casilla (o un botón de opción, `redonda`) con su texto en varias líneas; devuelve su alto.
    #[allow(clippy::too_many_arguments)]
    pub fn casilla(
        &mut self,
        l: &Lienzo,
        x: f32,
        y: f32,
        an: f32,
        i: usize,
        texto: &str,
        detalle: &str,
        redonda: bool,
        activa: bool,
    ) -> f32 {
        let t = self.tema;
        let z = Zona::Casilla(i);
        let letra = if redonda { Letra::ParrafoSemi } else { Letra::Parrafo };
        let al = self.letras.medir(texto, letra, an - 28.0).1;
        let al_detalle = if detalle.is_empty() {
            0.0
        } else {
            self.letras.medir(detalle, Letra::Parrafo, an - 28.0).1
        };
        let entera = Caja::new(x, y, an, (al + al_detalle).max(20.0));
        self.zona(entera, z, activa, texto);
        let marca = Caja::new(x, y, 20.0, 20.0);
        let radio = if redonda { 10.0 } else { 4.0 };
        if self.casillas[i] {
            let fondo = match (activa, self.sobre(z)) {
                (false, _) => t.texto_no,
                (_, true) => suave(t.enfasis, 0.9),
                _ => t.enfasis,
            };
            l.relleno(marca, radio, fondo);
            if redonda {
                l.circulo(x + 10.0, y + 10.0, if self.sobre(z) { 6.0 } else { 5.0 }, t.sobre_enfasis);
            } else {
                l.linea((x + 5.0, y + 10.5), (x + 8.5, y + 14.0), t.sobre_enfasis, 1.4);
                l.linea((x + 8.5, y + 14.0), (x + 15.0, y + 6.5), t.sobre_enfasis, 1.4);
            }
        } else {
            let fondo = if self.sobre(z) && activa { t.sutil } else { t.sutil_pulsado };
            l.relleno(marca, radio, fondo);
            l.borde(marca, radio, if activa { t.borde_fuerte } else { t.texto_no }, 1.0);
        }
        let color = if activa { t.texto } else { t.texto_no };
        self.parrafo(l, texto, x + 28.0, y, an - 28.0, letra, color);
        if !detalle.is_empty() {
            self.parrafo(l, detalle, x + 28.0, y + al, an - 28.0, Letra::Parrafo, t.texto2);
        }
        self.foco_en(l, z, entera, 4.0);
        entera.al
    }

    fn interior_campo(&self, c: Caja, i: usize) -> Caja {
        let izquierda = if self.campos[i].icono.is_some() { 36.0 } else { 11.0 };
        let derecha = if self.campos[i].numero { 64.0 } else { 10.0 };
        Caja::new(c.x + izquierda, c.y, c.an - izquierda - derecha, c.al)
    }

    pub fn cuadro(&mut self, l: &Lienzo, c: Caja, i: usize) {
        let t = self.tema;
        let letras = self.letras.clone();
        let z = Zona::Campo(i);
        let nombre = self.campos[i].nombre;
        self.zona(c, z, true, nombre);
        let con_foco = self.foco == z;
        let fondo = if con_foco && !t.oscuro {
            BLANCO
        } else if self.sobre(z) {
            t.control_encima
        } else {
            t.control
        };
        l.relleno(c.dentro(1.0, 1.0), 3.0, fondo);
        l.borde(c, 4.0, t.borde, 1.0);
        if con_foco {
            let y = c.abajo() - 1.0;
            l.linea((c.x + 2.0, y), (c.derecha() - 2.0, y), t.enfasis, 2.0);
        } else {
            let y = c.abajo() - 0.5;
            l.linea((c.x + 3.0, y), (c.derecha() - 3.0, y), t.borde_campo, 1.0);
        }
        let dentro = self.interior_campo(c, i);
        let q = &self.campos[i];
        if let Some(icono) = q.icono {
            let sitio = Caja::new(c.x + 8.0, c.y, 20.0, c.al);
            l.texto(&letras, icono, sitio, Letra::Icono, t.texto3, Lado::Centro);
        }
        if q.campo.vacio() {
            l.texto(&letras, &q.indicacion, dentro, Letra::Normal, t.texto3, Lado::Izquierda);
        }
        let Ok(d) = letras.disponer(&q.a_la_vista(), Letra::Normal, 100_000.0, dentro.al) else {
            return;
        };
        let x_de = |posicion: usize| posicion_x(&d, q.utf16(posicion));
        // Se desplaza lo justo para que el cursor se vea.
        let corrido = (x_de(q.campo.cursor) - dentro.an + 2.0).max(0.0);
        let (a, b) = q.campo.seleccion();
        l.recortado(dentro.dentro(-1.0, 0.0), || {
            if con_foco && a != b {
                let elegido = Caja::new(
                    dentro.x + x_de(a) - corrido,
                    dentro.y + 8.0,
                    x_de(b) - x_de(a),
                    dentro.al - 16.0,
                );
                l.relleno(elegido, 0.0, suave(t.enfasis, 0.35));
            }
            l.dispuesto(&d, dentro.x - corrido, dentro.y, t.texto);
            if con_foco && self.parpadeo {
                let x = dentro.x + x_de(q.campo.cursor) - corrido + 0.5;
                l.linea((x, dentro.y + 9.0), (x, dentro.abajo() - 9.0), t.texto, 1.0);
            }
        });
    }

    /// La tabla `i`, que pasa a ser la que se ve. `celda` da el texto de cada elemento y columna.
    pub fn dibujar_tabla(&mut self, l: &Lienzo, c: Caja, i: usize, celda: &dyn Fn(usize, usize) -> String) {
        let t = self.tema;
        let letras = self.letras.clone();
        self.tabla = i;
        let filas = Caja::new(c.x, c.y + 40.0, c.an, c.al - 40.0);
        self.tablas[i].filas = filas;
        let actual = self.tablas[i].desplazada;
        self.tablas[i].desplazar(actual);
        let columnas = self.columnas(i);
        for (n, (x, an)) in columnas.iter().enumerate() {
            let caja = Caja::new(*x, c.y, *an, 40.0);
            let titulo = self.tablas[i].columnas[n].titulo;
            self.zona(caja, Zona::Cabecera(n), true, titulo);
            if self.sobre(Zona::Cabecera(n)) {
                l.relleno(caja.dentro(0.0, 3.0), 4.0, t.sutil);
            }
            let sitio = Caja::new(x + 8.0, c.y, an - 8.0, 40.0);
            self.texto(l, titulo, sitio, Letra::Negrita, t.texto);
            // La flecha, solo si se ha pedido un orden distinto del de siempre.
            let tabla = &self.tablas[i];
            if let Some((columna, al_reves)) = tabla.orden
                && columna == n
                && tabla.orden != tabla.orden_inicial
            {
                let x = x + 14.0 + letras.ancho(titulo, Letra::Negrita);
                let flecha = Caja::new(x, c.y + 10.0, 16.0, 20.0);
                let dibujar = || {
                    l.texto(&letras, CHEVRON, flecha, Letra::IconoPequeno, t.texto2, Lado::Centro);
                };
                if al_reves {
                    dibujar();
                } else {
                    l.girado(flecha.x + 8.0, flecha.y + 10.0, dibujar);
                }
            }
        }
        for (n, (x, an)) in columnas.iter().enumerate().take(columnas.len() - 1) {
            let borde = Caja::new(x + an - 4.0, c.y, 8.0, 40.0);
            self.zona(borde, Zona::Borde(n), true, "");
            if self.encima == Some(Zona::Borde(n)) || self.pulsada == Some(Zona::Borde(n)) {
                let x = borde.x + 4.0;
                l.linea((x, c.y + 10.0), (x, c.y + 30.0), t.borde_fuerte, 1.0);
            }
        }

        let nombre = self.tablas[i].nombre;
        self.zona(filas, Zona::Tabla, true, nombre);
        let tabla = &self.tablas[i];
        let hueco = if tabla.maximo() > 0.0 { 14.0 } else { 0.0 };
        let vistas: Vec<(usize, usize, Caja)> = (tabla.primera()..tabla.visibles.len())
            .map(|n| {
                let (y, fin) = (tabla.arriba(n), tabla.arriba(n + 1));
                let caja = Caja::new(filas.x, filas.y + y - tabla.desplazada, filas.an - hueco, fin - y);
                (n, tabla.visibles[n], caja)
            })
            .take_while(|(_, _, caja)| caja.y < filas.abajo())
            .collect();
        let antes = self.recorte.replace(filas);
        for (n, _, caja) in &vistas {
            self.zona(*caja, Zona::Fila(*n), true, "");
        }
        self.recorte = antes;
        l.recortado(filas, || {
            let tabla = &self.tablas[i];
            for (posicion, elemento, caja) in &vistas {
                let elegida = tabla.elegidas.contains(elemento);
                if elegida || self.sobre(Zona::Fila(*posicion)) {
                    l.relleno(caja.dentro(0.0, 2.0), 4.0, t.sutil);
                }
                if elegida {
                    let marca = Caja::new(caja.x, caja.y + caja.al / 2.0 - 9.0, 3.0, 18.0);
                    l.relleno(marca, 1.5, t.enfasis);
                }
                if self.con_teclado && self.foco == Zona::Tabla && tabla.cursor == *posicion {
                    l.borde(caja.dentro(1.0, 1.0), 4.0, t.texto, 1.0);
                }
                for (n, (x, an)) in columnas.iter().enumerate() {
                    let destacada = tabla.columnas[n].destacada;
                    let sitio = Caja::new(x + if destacada { 6.0 } else { 8.0 }, caja.y, an - 16.0, caja.al);
                    let texto = celda(*elemento, n);
                    if caja.al > ALTO_FILA {
                        let sitio = sitio.dentro(0.0, 8.0);
                        self.texto(l, &texto, sitio, Letra::Parrafo, t.texto);
                        continue;
                    }
                    let (letra, color) = if destacada {
                        (Letra::Semi, t.enfasis_texto)
                    } else {
                        (Letra::Normal, t.texto)
                    };
                    self.texto(l, &texto, sitio, letra, color);
                }
            }
        });

        if let Some((al, y)) = self.tablas[i].tirador() {
            self.barra(l, filas, al, y);
        }
        if self.tablas[i].ocupada && self.dialogo.is_none() {
            self.anillo(l, filas.x + filas.an / 2.0, filas.y + filas.al / 2.0, 26.0);
        }
    }

    /// Posición y ancho de las columnas de una tabla ya colocada.
    pub fn columnas(&self, i: usize) -> Vec<(f32, f32)> {
        let t = &self.tablas[i];
        let hueco = if t.maximo() > 0.0 { 14.0 } else { 0.0 };
        t.repartir(t.filas.x, t.filas.an - hueco)
    }

    /// La columna que hay debajo del ratón en la tabla que se ve, con su ancho.
    pub fn columna_del_raton(&self) -> Option<(usize, f32)> {
        self.columnas(self.tabla)
            .into_iter()
            .enumerate()
            .find(|(_, (x, an))| self.raton.0 >= *x && self.raton.0 < x + an)
            .map(|(i, (_, an))| (i, an))
    }

    /// La barra de desplazamiento de `zona`, con un tirador de alto `al` en `y`.
    pub fn barra(&mut self, l: &Lienzo, zona: Caja, al: f32, y: f32) {
        let zona = Caja::new(zona.derecha() - 14.0, zona.y, 14.0, zona.al);
        self.zona(zona, Zona::Barra, true, "");
        let ancha = self.encima == Some(Zona::Barra) || self.pulsada == Some(Zona::Barra);
        let an = if ancha { 6.0 } else { 3.0 };
        let tirador = Caja::new(zona.x + 7.0 - an / 2.0, y, an, al);
        l.relleno(tirador, an / 2.0, self.tema.barra);
    }

    /// El anillo de «trabajando». Mientras se dibuje, la ventana se repinta sola.
    pub fn anillo(&mut self, l: &Lienzo, x: f32, y: f32, radio: f32) {
        self.girando = true;
        // Crece y encoge mientras gira.
        let vueltas = 0.12 + 0.3 * (1.0 - (self.giro * 3.0).cos());
        l.arco((x, y), radio, self.giro, vueltas, self.tema.enfasis, radio / 5.0);
    }

    fn flotante(&self, l: &Lienzo, c: Caja, radio: f32) {
        for (n, opacidad) in [(6.0, 0.15), (4.0, 0.2), (2.0, 0.3)] {
            let sombra = c.dentro(-n, -n);
            let sombra = Caja { y: sombra.y + 3.0, ..sombra };
            l.relleno(sombra, radio + n, suave(self.tema.sombra, opacidad));
        }
        l.relleno(c, radio, self.tema.flotante);
        l.borde(c, radio, self.tema.linea, 1.0);
    }

    fn dibujar_opciones(&mut self, l: &Lienzo, i: usize) {
        let t = self.tema;
        let Some(campo) = self.caja_de(Zona::Lista(i)) else {
            return;
        };
        let opciones = self.listas[i].opciones.clone();
        let al = opciones.len() as f32 * 36.0 + 8.0;
        let y = if campo.abajo() + 4.0 + al > self.al {
            (campo.y - 4.0 - al).max(4.0)
        } else {
            campo.abajo() + 4.0
        };
        let c = Caja::new(campo.x, y, campo.an, al);
        self.zona(Caja::new(0.0, 0.0, self.an, self.al), Zona::Fuera, true, "");
        self.flotante(l, c, 8.0);
        for (n, nombre) in opciones.into_iter().enumerate() {
            let fila = Caja::new(c.x + 4.0, c.y + 4.0 + n as f32 * 36.0, c.an - 8.0, 36.0);
            let z = Zona::Opcion(n);
            self.zona(fila, z, true, nombre);
            let elegida = self.listas[i].elegida == n;
            if elegida || self.sobre(z) {
                l.relleno(fila.dentro(1.0, 2.0), 4.0, t.sutil);
            }
            if elegida {
                l.relleno(Caja::new(fila.x + 1.0, fila.y + 10.0, 3.0, 16.0), 1.5, t.enfasis);
            }
            let sitio = Caja::new(fila.x + 12.0, fila.y, fila.an - 14.0, fila.al);
            self.texto(l, nombre, sitio, Letra::Normal, t.texto);
        }
    }

    fn dibujar_dialogo(&mut self, l: &Lienzo) {
        let t = self.tema;
        let letras = self.letras.clone();
        let Some(d) = &self.dialogo else { return };
        let (titulo, texto) = (d.pregunta.titulo.clone(), d.pregunta.texto.clone());
        let (botones, desplazado) = (d.botones(), d.desplazado);
        // Detrás solo siguen vivos los botones de la barra de título.
        self.partes
            .retain(|p| matches!(p.zona, Zona::Minimizar | Zona::Maximizar | Zona::Cerrar));
        l.relleno(Caja::new(0.0, 0.0, self.an, self.al), 0.0, t.sombra);
        self.zona(Caja::new(0.0, ALTO_TITULO, self.an, self.al), Zona::Fuera, true, "");

        // Los resúmenes largos (la IA, una actualización de todo), más anchos y con desplazamiento.
        let largo = letras.medir(&texto, Letra::Parrafo, 412.0).1 > 220.0;
        let an = (if largo { 640.0_f32 } else { 460.0 }).min(self.an - 32.0);
        let entero = letras.medir(&texto, Letra::Parrafo, an - 60.0).1;
        let alto = entero.min(460.0).min(self.al - 220.0).max(20.0);
        let al = 64.0 + alto + 24.0 + 80.0;
        let c = Caja::new(
            ((self.an - an) / 2.0).round(),
            ((self.al - al) / 2.0).round().max(4.0),
            an,
            al,
        );
        self.flotante(l, c, 8.0);
        let sitio = Caja::new(c.x + 24.0, c.y + 24.0, an - 48.0, 28.0);
        self.texto(l, &titulo, sitio, Letra::Grande, t.texto);
        let hueco = Caja::new(c.x + 24.0, c.y + 64.0, an - 48.0, alto);
        let maximo = (entero - alto).max(0.0);
        let desplazado = desplazado.clamp(0.0, maximo);
        if let Some(d) = &mut self.dialogo {
            d.maximo = maximo;
            d.desplazado = desplazado;
        }
        self.zona(hueco, Zona::Estado, true, &format!("{titulo}\n{texto}"));
        l.recortado(hueco.dentro(0.0, -2.0), || {
            let sitio = Caja::new(hueco.x, hueco.y - desplazado, an - 60.0, entero + 4.0);
            self.texto(l, &texto, sitio, Letra::Parrafo, t.texto);
        });
        if maximo > 0.0 {
            let al = (alto * alto / entero).max(28.0);
            let y = hueco.y + (alto - al) * desplazado / maximo;
            self.barra(l, Caja { an: hueco.an + 14.0, ..hueco }, al, y);
        }

        let pie = c.abajo() - 80.0;
        l.linea((c.x + 1.0, pie), (c.derecha() - 1.0, pie), t.linea, 1.0);
        let n = botones.len() as f32;
        let ancho_uno = (an - 48.0 - 8.0 * (n - 1.0)) / n;
        for (i, (nombre, respuesta)) in botones.into_iter().enumerate() {
            let b = Caja::new(c.x + 24.0 + i as f32 * (ancho_uno + 8.0), pie + 24.0, ancho_uno, 32.0);
            let z = Zona::Dialogo(i);
            self.zona(b, z, true, &nombre);
            let estilo = if respuesta == Respuesta::Principal {
                Estilo::Principal
            } else {
                Estilo::Normal
            };
            let color = self.fondo_boton(l, b, z, true, estilo);
            l.texto(&letras, &nombre, b, Letra::Normal, color, Lado::Centro);
        }
    }

    fn dibujar_aviso(&self, l: &Lienzo, texto: &str) {
        let (an, al) = self.letras.medir(texto, Letra::Parrafo, 380.0);
        let (x, y) = self.raton;
        let mut c = Caja::new(x, y + 20.0, an.min(380.0).ceil() + 18.0, (al + 14.0).min(self.al - 8.0));
        c.x = c.x.min(self.an - c.an - 8.0).max(8.0);
        if c.abajo() > self.al - 4.0 {
            c.y = (y - c.al - 8.0).max(4.0);
        }
        self.flotante(l, c, 4.0);
        let sitio = Caja::new(c.x + 9.0, c.y + 6.0, c.an - 16.0, c.al - 10.0);
        self.texto(l, texto, sitio, Letra::Parrafo, self.tema.texto);
    }

    // ───────────────────────────── Foco y ratón ─────────────────────────────

    pub fn caja_de(&self, z: Zona) -> Option<Caja> {
        self.partes.iter().find(|p| p.zona == z).map(|p| p.caja)
    }

    /// Lo que se ve de una zona.
    pub fn vista_de(&self, z: Zona) -> Option<Caja> {
        self.partes.iter().find(|p| p.zona == z).map(|p| p.vista)
    }

    /// La opción elegida del desplegable abierto, si hay alguno.
    pub fn opcion_elegida(&self) -> Option<usize> {
        self.desplegada.map(|i| self.listas[i].elegida)
    }

    /// Pulsa una zona cuando la ventana acabe con lo que está haciendo.
    pub fn pulsar_luego(&mut self, z: Zona) {
        self.pendiente = Some(z);
        // SAFETY: ventana propia.
        let _ = unsafe { PostMessageW(Some(self.ventana), WM_PULSAR, WPARAM(0), LPARAM(0)) };
    }

    /// La zona que hay en un punto y si se puede usar.
    pub fn en(&self, x: f32, y: f32) -> Option<(Zona, bool)> {
        self.partes
            .iter()
            .rev()
            .find(|p| p.vista.contiene(x, y))
            .map(|p| (p.zona, p.activa))
    }

    pub fn enfocar(&mut self, z: Zona) {
        let cambia = self.foco != z;
        self.foco = z;
        self.parpadeo = true;
        // SAFETY: temporizador de la ventana propia.
        unsafe {
            if matches!(z, Zona::Campo(_)) {
                SetTimer(Some(self.ventana), T_PARPADEO, GetCaretBlinkTime().min(2000), None);
            } else {
                let _ = KillTimer(Some(self.ventana), T_PARPADEO);
            }
        }
        if cambia {
            accesible::foco(self);
        }
    }

    /// El cuadro de texto con el foco.
    fn escribiendo(&self) -> Option<usize> {
        match self.foco {
            Zona::Campo(i) if self.dialogo.is_none() => Some(i),
            _ => None,
        }
    }

    /// Pregunta encima de la ventana; la respuesta llega por el canal (Cerrar si se cierra la ventana).
    pub fn preguntar(&mut self, pregunta: Pregunta, respuesta: Sender<Respuesta>) {
        if self.dialogo.is_none() {
            self.foco_antes = self.foco;
        }
        self.desplegada = None;
        self.aviso = None;
        self.dialogo = Some(Dialogo {
            pregunta,
            respuesta,
            desplazado: 0.0,
            maximo: 0.0,
        });
        self.enfocar(Zona::Dialogo(0));
        self.repintar();
    }

    /// Un mensaje con un solo botón, sin esperar respuesta.
    pub fn informar(&mut self, titulo: &str, texto: &str) {
        self.preguntar(Pregunta::aviso(titulo, texto), channel().0);
    }

    fn contestar(&mut self, i: usize) {
        if let Some(d) = self.dialogo.take() {
            let respuesta = d.botones().get(i).map_or(Respuesta::Cerrar, |(_, r)| *r);
            // Si nadie espera la respuesta (un simple aviso), da igual.
            let _ = d.respuesta.send(respuesta);
            self.enfocar(self.foco_antes);
        }
    }

    /// Lleva el cursor del cuadro de texto a donde se ha pulsado.
    fn cursor_en(&mut self, i: usize, x: f32, seleccionando: bool) {
        let Some(caja) = self.caja_de(Zona::Campo(i)) else {
            return;
        };
        let dentro = self.interior_campo(caja, i);
        let q = &mut self.campos[i];
        if let Ok(d) = self.letras.disponer(&q.a_la_vista(), Letra::Normal, 100_000.0, dentro.al) {
            let corrido = (posicion_x(&d, q.utf16(q.campo.cursor)) - dentro.an + 2.0).max(0.0);
            let (mut detras, mut sobre) = (BOOL(0), BOOL(0));
            let mut m = Default::default();
            // SAFETY: estructuras propias.
            let hallado = unsafe { d.HitTestPoint(x - dentro.x + corrido, 1.0, &mut detras, &mut sobre, &mut m) };
            if hallado.is_ok() {
                let p = m.textPosition + if detras.as_bool() { m.length } else { 0 };
                q.campo.mover(q.desde_utf16(p), seleccionando);
            }
        }
        self.parpadeo = true;
        self.repintar();
    }

    fn cambiar_tema(&mut self) {
        self.tema = Tema::actual();
        let oscuro = BOOL::from(self.tema.oscuro);
        // SAFETY: atributo propio de la ventana con su tamaño.
        let _ = unsafe {
            DwmSetWindowAttribute(
                self.ventana,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&raw const oscuro).cast(),
                size_of::<BOOL>() as u32,
            )
        };
        self.repintar();
    }

    /// Las coordenadas de pantalla de una caja (para la accesibilidad).
    pub fn en_pantalla(&self, c: Caja) -> (f64, f64, f64, f64) {
        let mut p = POINT::default();
        // SAFETY: ventana propia.
        let _ = unsafe { ClientToScreen(self.ventana, &mut p) };
        let e = f64::from(self.escala);
        (
            f64::from(p.x) + f64::from(c.x) * e,
            f64::from(p.y) + f64::from(c.y) * e,
            f64::from(c.an) * e,
            f64::from(c.al) * e,
        )
    }

    pub fn desde_pantalla(&self, x: f64, y: f64) -> (f32, f32) {
        let mut p = POINT { x: x as i32, y: y as i32 };
        // SAFETY: ventana propia.
        let _ = unsafe { ScreenToClient(self.ventana, &mut p) };
        (p.x as f32 / self.escala, p.y as f32 / self.escala)
    }
}

// ───────────────────────────── La ventana abierta: marco + vista ─────────────────────────────

impl Abierta {
    fn pintar(&mut self) {
        let m = &mut self.marco;
        let (an, al) = ((m.an * m.escala).round() as u32, (m.al * m.escala).round() as u32);
        let lienzo = match m.lienzo.take() {
            Some(l) => l,
            None => match Lienzo::new(m.ventana, an, al, 96.0 * m.escala, m.icono_grande) {
                Ok(l) => l,
                Err(_) => return,
            },
        };
        lienzo.empezar(if m.mica { TRANSPARENTE } else { m.tema.fondo });
        let giraba = m.girando;
        m.girando = false;
        m.partes.clear();
        m.barra_titulo(&lienzo);
        self.vista.dibujar(m, &lienzo);
        if let Some(i) = m.desplegada {
            m.dibujar_opciones(&lienzo, i);
        }
        if m.dialogo.is_some() {
            m.dibujar_dialogo(&lienzo);
        }
        if let Some(texto) = m.aviso.clone() {
            m.dibujar_aviso(&lienzo, &texto);
        }
        // Solo hay animación mientras se trabaja: en reposo la ventana no gasta nada.
        if m.girando != giraba {
            // SAFETY: temporizador de la ventana propia.
            unsafe {
                if m.girando {
                    SetTimer(Some(m.ventana), T_GIRO, 33, None);
                } else {
                    let _ = KillTimer(Some(m.ventana), T_GIRO);
                }
            }
        }
        // Si se pierde el dispositivo de dibujo, se crea otro en la siguiente pintada.
        if lienzo.terminar().is_ok() {
            m.lienzo = Some(lienzo);
        } else {
            m.repintar();
        }
    }

    fn medir_ventana(&mut self) {
        let m = &mut self.marco;
        let mut r = RECT::default();
        // SAFETY: ventana propia.
        unsafe {
            let _ = GetClientRect(m.ventana, &mut r);
            m.escala = GetDpiForWindow(m.ventana) as f32 / 96.0;
        }
        if r.right == 0 || r.bottom == 0 {
            return; // Minimizada.
        }
        m.an = r.right as f32 / m.escala;
        m.al = r.bottom as f32 / m.escala;
        if let Some(l) = &m.lienzo
            && l.redimensionar(r.right as u32, r.bottom as u32, 96.0 * m.escala).is_err()
        {
            m.lienzo = None;
        }
        self.pintar();
    }

    pub fn activar(&mut self, z: Zona) {
        let (m, v) = (&mut self.marco, &mut self.vista);
        let sistema = |orden: u32| {
            // SAFETY: se manda a la cola: se atiende cuando este mensaje haya terminado.
            let _ = unsafe { PostMessageW(Some(m.ventana), WM_SYSCOMMAND, WPARAM(orden as usize), LPARAM(0)) };
        };
        if !m.partes.iter().any(|p| p.zona == z && p.activa) {
            return;
        }
        match z {
            Zona::Minimizar => sistema(SC_MINIMIZE),
            // SAFETY: consulta de una ventana propia.
            Zona::Maximizar if unsafe { IsZoomed(m.ventana) }.as_bool() => sistema(SC_RESTORE),
            Zona::Maximizar => sistema(SC_MAXIMIZE),
            Zona::Cerrar => m.cerrar(),
            Zona::Pestana(i) => {
                m.pestana = i;
                v.cambiado(m, z);
            }
            Zona::Lista(i) => m.desplegada = if m.desplegada.is_some() { None } else { Some(i) },
            Zona::Fuera => m.desplegada = None,
            Zona::Opcion(n) => {
                if let Some(i) = m.desplegada.take() {
                    m.listas[i].elegida = n;
                    v.cambiado(m, Zona::Lista(i));
                }
            }
            Zona::Casilla(i) => {
                m.casillas[i] = !m.casillas[i];
                v.cambiado(m, z);
            }
            Zona::Cabecera(i) => {
                let t = &mut m.tablas[m.tabla];
                t.orden = Some((i, t.orden == Some((i, false))));
                v.cambiado(m, z);
            }
            Zona::Boton(a) => v.activar(m, a),
            Zona::Dialogo(i) => m.contestar(i),
            _ => {}
        }
        m.repintar();
    }

    fn mover_raton(&mut self, x: f32, y: f32) {
        let m = &mut self.marco;
        let antes = (m.encima, m.raton);
        m.raton = (x, y);
        match m.pulsada {
            Some(Zona::Barra) => {
                if let Some(d) = &mut m.dialogo {
                    d.desplazado += (y - antes.1.1) * (d.maximo / 200.0).max(1.0);
                } else if let Some(t) = m.tablas.get_mut(m.tabla)
                    && let Some((al, _)) = t.tirador()
                {
                    let recorrido = (t.filas.al - al).max(1.0);
                    t.desplazar((y - m.arrastre - t.filas.y) / recorrido * t.maximo());
                } else {
                    self.vista.desplazar(m, (y - antes.1.1) * 1.3);
                }
                m.repintar();
                return;
            }
            Some(Zona::Borde(i)) => {
                m.tablas[m.tabla].ensanchar(i, x - antes.1.0);
                m.repintar();
                return;
            }
            Some(Zona::Campo(i)) => m.cursor_en(i, x, true),
            _ => {}
        }
        m.encima = m.en(x, y).map(|(z, _)| z);
        if m.encima != antes.0 {
            m.repintar();
        }
        if antes.1 != m.raton {
            if m.aviso.take().is_some() {
                m.repintar();
            }
            // SAFETY: temporizador de la ventana propia.
            unsafe { SetTimer(Some(m.ventana), T_AVISO, 500, None) };
        }
    }

    fn salir_raton(&mut self) {
        let m = &mut self.marco;
        m.siguiendo = false;
        m.encima = None;
        m.aviso = None;
        // SAFETY: temporizador de la ventana propia.
        let _ = unsafe { KillTimer(Some(m.ventana), T_AVISO) };
        m.repintar();
    }

    fn pulsar(&mut self, x: f32, y: f32) {
        let m = &mut self.marco;
        m.raton = (x, y);
        m.con_teclado = false;
        m.aviso = None;
        let Some((z, true)) = m.en(x, y) else {
            return;
        };
        m.encima = Some(z);
        m.pulsada = Some(z);
        match z {
            Zona::Campo(i) => {
                m.enfocar(z);
                m.cursor_en(i, x, tecla(VK_SHIFT));
            }
            Zona::Fila(n) => {
                m.enfocar(Zona::Tabla);
                m.tablas[m.tabla].elegir(n, tecla(VK_CONTROL), tecla(VK_SHIFT));
                self.vista.cambiado(m, Zona::Tabla);
            }
            Zona::Barra if m.dialogo.is_none() => {
                if let Some(t) = m.tablas.get(m.tabla) {
                    let (al, arriba) = t.tirador().unwrap_or_default();
                    // Fuera del tirador: se lleva su centro al ratón.
                    m.arrastre = if y >= arriba && y < arriba + al {
                        y - arriba
                    } else {
                        al / 2.0
                    };
                    self.mover_raton(x, y);
                }
            }
            // Los desplegables se cierran al pulsar fuera, sin esperar a soltar.
            Zona::Fuera => m.desplegada = None,
            z if z.con_tabulador() => m.enfocar(z),
            _ => {}
        }
        self.marco.repintar();
    }

    fn soltar(&mut self, x: f32, y: f32) {
        let m = &mut self.marco;
        let Some(z) = m.pulsada.take() else { return };
        let encima = m.en(x, y);
        m.encima = encima.map(|(z, _)| z);
        if encima == Some((z, true)) && z != Zona::Fuera {
            self.activar(z);
        }
        self.marco.repintar();
    }

    fn rueda(&mut self, pasos: f32) {
        let m = &mut self.marco;
        if m.desplegada.is_some() {
            return;
        }
        let mut lineas = 3u32;
        // SAFETY: el destino es un u32, como pide SPI_GETWHEELSCROLLLINES.
        let _ = unsafe {
            SystemParametersInfoW(
                SPI_GETWHEELSCROLLLINES,
                0,
                Some((&raw mut lineas).cast()),
                Default::default(),
            )
        };
        let paso = |alto: f32| {
            if lineas == u32::MAX {
                alto
            } else {
                lineas as f32 * ALTO_FILA
            }
        };
        if let Some(d) = &mut m.dialogo {
            d.desplazado -= pasos * paso(200.0);
        } else if let Some(t) = m.tablas.get_mut(m.tabla) {
            t.desplazar(t.desplazada - pasos * paso(t.filas.al));
        } else {
            self.vista.desplazar(m, -pasos * paso(400.0));
        }
        m.aviso = None;
        m.repintar();
    }

    // ───────────────────────────── Teclado ─────────────────────────────

    fn tabular(&mut self, atras: bool) {
        let m = &mut self.marco;
        let paradas: Vec<Zona> = m
            .partes
            .iter()
            .filter(|p| p.activa && p.zona.con_tabulador())
            .map(|p| p.zona)
            .collect();
        if paradas.is_empty() {
            return;
        }
        let n = paradas.len();
        let i = match paradas.iter().position(|z| *z == m.foco) {
            Some(i) if atras => (i + n - 1) % n,
            Some(i) => (i + 1) % n,
            None => 0,
        };
        m.enfocar(paradas[i]);
        if let Some(i) = m.escribiendo() {
            m.campos[i].campo.todo();
        }
        // Si ha quedado fuera de la vista, se desplaza hasta que se vea.
        if let Some((caja, vista)) = m
            .partes
            .iter()
            .find(|p| p.zona == m.foco)
            .map(|p| (p.caja, p.vista))
            && vista.al < caja.al
        {
            let cuanto = if vista.y > caja.y || vista.al == 0.0 && caja.y < m.al / 2.0 {
                -(caja.al + 40.0) - (m.al / 2.0 - caja.y).max(0.0)
            } else {
                caja.al + 40.0 + (caja.y - m.al / 2.0).max(0.0)
            };
            self.vista.desplazar(m, cuanto);
        }
    }

    /// Devuelve false si la tecla no es para la ventana.
    fn pulsar_tecla(&mut self, v: VIRTUAL_KEY) -> bool {
        let (ctrl, mayus) = (tecla(VK_CONTROL), tecla(VK_SHIFT));
        let m = &mut self.marco;
        m.aviso = None;
        if let Some(d) = &mut m.dialogo {
            match v {
                VK_ESCAPE => {
                    let ultimo = d.botones().len() - 1;
                    m.contestar(ultimo);
                    return true;
                }
                VK_UP => d.desplazado -= 40.0,
                VK_DOWN => d.desplazado += 40.0,
                VK_PRIOR => d.desplazado -= 300.0,
                VK_NEXT => d.desplazado += 300.0,
                _ => {}
            }
        }
        match v {
            VK_TAB => {
                m.con_teclado = true;
                m.desplegada = None;
                self.tabular(mayus);
                return true;
            }
            VK_ESCAPE if m.desplegada.is_some() => {
                m.desplegada = None;
                return true;
            }
            VK_ESCAPE => {
                self.activar(Zona::Boton(Accion::Cancelar));
                return true;
            }
            VK_F5 => {
                self.activar(Zona::Boton(Accion::Recargar));
                return true;
            }
            _ => {}
        }
        match m.foco {
            Zona::Campo(i) => self.tecla_campo(i, v, ctrl, mayus),
            Zona::Tabla if m.tabla < m.tablas.len() => {
                let t = &mut m.tablas[m.tabla];
                let pagina = (t.filas.al / ALTO_FILA) as isize - 1;
                let filas = match v {
                    VK_UP => -1,
                    VK_DOWN => 1,
                    VK_PRIOR => -pagina,
                    VK_NEXT => pagina,
                    VK_HOME => -(t.visibles.len() as isize),
                    VK_END => t.visibles.len() as isize,
                    _ if v.0 == u16::from(b'A') && ctrl => {
                        t.todas();
                        return true;
                    }
                    _ => return false,
                };
                m.con_teclado = true;
                t.mover(filas, mayus);
                self.vista.cambiado(m, Zona::Tabla);
                accesible::foco(m);
                true
            }
            Zona::Lista(i) if matches!(v, VK_UP | VK_DOWN) => {
                let lista = &mut m.listas[i];
                lista.elegida = if v == VK_UP {
                    lista.elegida.saturating_sub(1)
                } else {
                    (lista.elegida + 1).min(lista.opciones.len() - 1)
                };
                self.vista.cambiado(m, Zona::Lista(i));
                true
            }
            Zona::Lista(_) if m.desplegada.is_some() && matches!(v, VK_SPACE | VK_RETURN) => {
                m.desplegada = None;
                true
            }
            z if matches!(v, VK_SPACE | VK_RETURN) => {
                self.activar(z);
                true
            }
            _ => false,
        }
    }

    fn tecla_campo(&mut self, i: usize, v: VIRTUAL_KEY, ctrl: bool, mayus: bool) -> bool {
        let m = &mut self.marco;
        let ventana = m.ventana;
        let q = &mut m.campos[i];
        let antes = q.campo.texto();
        let campo = &mut q.campo;
        match v {
            VK_LEFT => campo.paso(true, ctrl, mayus),
            VK_RIGHT => campo.paso(false, ctrl, mayus),
            VK_HOME => campo.mover(0, mayus),
            VK_END => campo.fin(mayus),
            VK_BACK => campo.borrar(true, ctrl),
            VK_DELETE => campo.borrar(false, ctrl),
            VK_RETURN => {
                self.vista.entrar(m, i);
                return true;
            }
            VK_UP | VK_DOWN if q.numero => {
                self.vista
                    .activar(m, if v == VK_UP { Accion::Mas } else { Accion::Menos });
                return true;
            }
            _ if ctrl => match u8::try_from(v.0).unwrap_or_default() {
                b'A' => campo.todo(),
                b'C' if !q.secreto => copiar(ventana, &campo.seleccionado()),
                b'X' if !q.secreto => {
                    copiar(ventana, &campo.seleccionado());
                    campo.insertar("");
                }
                b'V' => {
                    if let Some(t) = pegar(ventana) {
                        self.insertar(i, &t);
                        return true;
                    }
                }
                _ => return false,
            },
            _ => return false,
        }
        self.escrito(i, &antes);
        true
    }

    fn insertar(&mut self, i: usize, texto: &str) {
        let q = &mut self.marco.campos[i];
        let antes = q.campo.texto();
        if q.numero {
            let cifras: String = texto.chars().filter(char::is_ascii_digit).collect();
            if !cifras.is_empty() && antes.len() + cifras.len() <= 6 {
                q.campo.insertar(&cifras);
            }
        } else {
            q.campo.insertar(texto);
        }
        self.escrito(i, &antes);
    }

    /// Después de tocar un cuadro de texto: el cursor se ve y, si el texto ha cambiado, se avisa a la vista.
    fn escrito(&mut self, i: usize, antes: &str) {
        let m = &mut self.marco;
        m.enfocar(m.foco);
        if m.campos[i].campo.texto() != antes {
            self.vista.cambiado(m, Zona::Campo(i));
        }
        self.marco.repintar();
    }

    fn escribir(&mut self, texto: &str) {
        if let Some(i) = self.marco.escribiendo() {
            self.insertar(i, texto);
        }
    }

    /// Para la accesibilidad: selecciona una fila, sola o cambiando la de las demás lo justo.
    pub fn elegir_fila(&mut self, posicion: usize, sumar: bool) {
        let m = &mut self.marco;
        m.tablas[m.tabla].elegir(posicion, sumar, false);
        self.vista.cambiado(m, Zona::Tabla);
        self.marco.repintar();
    }

    /// Para la accesibilidad: pone el texto de un cuadro.
    pub fn poner_texto(&mut self, i: usize, texto: &str) {
        self.marco.campos[i].campo.todo();
        self.insertar(i, texto);
    }

    fn temporizador(&mut self, id: usize) {
        let m = &mut self.marco;
        match id {
            T_GIRO => {
                m.giro += 0.03;
                m.repintar();
            }
            T_PARPADEO => {
                m.parpadeo = !m.parpadeo;
                m.repintar();
            }
            _ => {
                // SAFETY: temporizador de la ventana propia.
                let _ = unsafe { KillTimer(Some(m.ventana), T_AVISO) };
                if m.pulsada.is_none() && m.desplegada.is_none() && m.dialogo.is_none() {
                    m.aviso = m.encima.and_then(|z| self.vista.explicar(m, z));
                    if m.aviso.is_some() {
                        m.repintar();
                    }
                }
            }
        }
    }

    fn recoger(&mut self) {
        while let Ok(r) = self.marco.recados.try_recv() {
            match r {
                Recado::Preguntar(p, respuesta) => self.marco.preguntar(p, respuesta),
                r => self.vista.recado(&mut self.marco, r),
            }
        }
        self.marco.repintar();
    }
}

fn posicion_x(d: &windows::Win32::Graphics::DirectWrite::IDWriteTextLayout, posicion: u32) -> f32 {
    let (mut x, mut y) = (0.0, 0.0);
    let mut m = Default::default();
    // SAFETY: estructuras propias.
    let _ = unsafe { d.HitTestTextPosition(posicion, false, &mut x, &mut y, &mut m) };
    x
}

fn copiar(ventana: HWND, texto: &str) {
    if texto.is_empty() {
        return;
    }
    let t = ancho(texto);
    // SAFETY: la memoria pasa a ser del portapapeles si SetClipboardData la acepta.
    unsafe {
        if OpenClipboard(Some(ventana)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(m) = GlobalAlloc(GMEM_MOVEABLE, t.len() * 2) {
            let p = GlobalLock(m).cast::<u16>();
            if !p.is_null() {
                p.copy_from_nonoverlapping(t.as_ptr(), t.len());
                let _ = GlobalUnlock(m);
                let _ = SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(m.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

fn pegar(ventana: HWND) -> Option<String> {
    // SAFETY: el texto se copia antes de cerrar el portapapeles y no se lee más allá de su tamaño.
    unsafe {
        OpenClipboard(Some(ventana)).ok()?;
        let texto = GetClipboardData(u32::from(CF_UNICODETEXT.0)).ok().and_then(|h| {
            let m = HGLOBAL(h.0);
            let p = GlobalLock(m).cast::<u16>();
            if p.is_null() {
                return None;
            }
            let todo = std::slice::from_raw_parts(p, GlobalSize(m) / 2);
            let n = todo.iter().position(|c| *c == 0).unwrap_or(todo.len());
            let t = String::from_utf16_lossy(&todo[..n]);
            let _ = GlobalUnlock(m);
            Some(t)
        });
        let _ = CloseClipboard();
        texto
    }
}

// ───────────────────────────── Windows ─────────────────────────────

thread_local! {
    static VENTANAS: RefCell<HashMap<isize, Rc<RefCell<Abierta>>>> = RefCell::default();
    /// Primera mitad de un carácter que llega en dos mensajes (emojis).
    static MEDIO: RefCell<Option<u16>> = const { RefCell::new(None) };
}

/// Usa una ventana, salvo que ya se esté usando (Windows manda algunos mensajes mientras se atiende otro).
pub fn con<R>(ventana: HWND, f: impl FnOnce(&mut Abierta) -> R) -> Option<R> {
    let abierta = VENTANAS.with(|v| v.borrow().get(&(ventana.0 as isize)).cloned())?;
    let mut abierta = abierta.try_borrow_mut().ok()?;
    Some(f(&mut abierta))
}

pub struct Forma {
    pub titulo: String,
    /// Tamaño del interior y el mínimo, sin escala.
    pub tamano: (f32, f32),
    pub minimo: (f32, f32),
    /// No se puede cambiar de tamaño ni minimizar.
    pub fija: bool,
    /// La ventana desde la que se abre, y si esta la bloquea hasta que se cierre.
    pub duena: Option<HWND>,
    pub bloquea: bool,
}

/// Abre una ventana. `crear` prepara los controles y devuelve la vista.
pub fn abrir(f: Forma, crear: impl FnOnce(&mut Marco) -> Box<dyn Vista>) -> Result<HWND> {
    // SAFETY: todo el uso de Win32 va en este hilo, con estructuras propias.
    unsafe {
        let instancia: HINSTANCE = GetModuleHandleW(None)?.into();
        let icono = |lado: i32| {
            LoadImageW(
                Some(instancia),
                windows::core::PCWSTR(1 as _),
                IMAGE_ICON,
                lado,
                lado,
                LR_DEFAULTCOLOR,
            )
            .map(|h| HICON(h.0))
            .unwrap_or_default()
        };
        let clase = w!("WinGestor.Ventana");
        // Con la segunda ventana la clase ya existe: no pasa nada.
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(procedimiento),
            hInstance: instancia,
            hIcon: icono(32),
            hIconSm: icono(16),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: clase,
            ..Default::default()
        });

        let letras = Letras::new()?;
        // Sin menú de sistema: si no, Windows dibuja sus botones de cerrar debajo de los nuestros.
        let mut estilo = WS_OVERLAPPEDWINDOW & !WS_SYSMENU;
        if f.fija {
            estilo &= !(WS_MAXIMIZEBOX | WS_MINIMIZEBOX);
        }
        let t = ancho(&f.titulo);
        let ventana = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            clase,
            pcwstr(&t),
            estilo,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            100,
            100,
            f.duena,
            None,
            Some(instancia),
            None,
        )?;

        let ppp = GetDpiForWindow(ventana);
        let e = |v: f32| (v * ppp as f32 / 96.0).round() as i32;
        let borde = GetSystemMetricsForDpi(SM_CXFRAME, ppp) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, ppp);
        let area = area_de_trabajo(f.duena.unwrap_or(ventana));
        let an = (e(f.tamano.0) + 2 * borde).min(area.right - area.left);
        let al = (e(f.tamano.1) + borde).min(area.bottom - area.top);

        let (envio, recados) = channel();
        let mut marco = Marco {
            ventana,
            bloqueada: f.duena.filter(|_| f.bloquea),
            icono_grande: icono(e(48.0).max(48)),
            titulo: f.titulo,
            escala: ppp as f32 / 96.0,
            an: f.tamano.0,
            al: f.tamano.1,
            minimo: f.minimo,
            fija: f.fija,
            alto_pedido: None,
            letras: Rc::new(letras),
            lienzo: None,
            tema: Tema::actual(),
            mica: false,
            recados,
            envio: Envio::new(envio, ventana),
            pestana: 0,
            campos: Vec::new(),
            listas: Vec::new(),
            casillas: Vec::new(),
            tablas: Vec::new(),
            tabla: 0,
            desplegada: None,
            dialogo: None,
            partes: Vec::new(),
            pendiente: None,
            recorte: None,
            foco: Zona::Tabla,
            foco_antes: Zona::Tabla,
            con_teclado: false,
            encima: None,
            pulsada: None,
            raton: (-1.0, -1.0),
            siguiendo: false,
            arrastre: 0.0,
            parpadeo: true,
            girando: false,
            giro: 0.0,
            aviso: None,
        };

        // Mica en toda la ventana y esquinas redondeadas.
        let margenes = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(ventana, &margenes);
        let mica = DWMSBT_MAINWINDOW;
        marco.mica = DwmSetWindowAttribute(
            ventana,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&raw const mica).cast(),
            size_of_val(&mica) as u32,
        )
        .is_ok();
        marco.cambiar_tema();
        let vista = crear(&mut marco);
        VENTANAS.with(|v| {
            v.borrow_mut()
                .insert(ventana.0 as isize, Rc::new(RefCell::new(Abierta { marco, vista })))
        });

        let centro = f
            .duena
            .and_then(|d| {
                let mut r = RECT::default();
                GetWindowRect(d, &mut r).ok().map(|()| r)
            })
            .unwrap_or(area);
        let dentro = |centro: i32, largo: i32, desde: i32, hasta: i32| {
            (centro - largo / 2).clamp(desde, (hasta - largo).max(desde))
        };
        SetWindowPos(
            ventana,
            None,
            dentro((centro.left + centro.right) / 2, an, area.left, area.right),
            dentro((centro.top + centro.bottom) / 2, al, area.top, area.bottom),
            an,
            al,
            SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE,
        )?;
        if let Some(d) = f.duena.filter(|_| f.bloquea) {
            let _ = EnableWindow(d, false);
        }
        let _ = ShowWindow(ventana, if f.duena.is_some() { SW_SHOW } else { SW_SHOWDEFAULT });
        Ok(ventana)
    }
}

fn area_de_trabajo(ventana: HWND) -> RECT {
    let mut monitor = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: estructura propia con su tamaño.
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromWindow(ventana, MONITOR_DEFAULTTONEAREST), &mut monitor);
    }
    monitor.rcWork
}

/// Abre un archivo o una página con el programa que tenga Windows para eso.
pub fn abrir_con_windows(que: impl AsRef<std::ffi::OsStr>) {
    let que = ancho(que);
    // SAFETY: cadenas terminadas en cero que viven durante la llamada.
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            pcwstr(&que),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Atiende los mensajes hasta que se cierra la última ventana.
pub fn atender() {
    let mut m = MSG::default();
    // SAFETY: bucle de mensajes de este hilo.
    unsafe {
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}

/// Las ventanas que se ajustan a su contenido: crecen o encogen desde el centro, sin salirse de la pantalla.
fn ajustar_alto(ventana: HWND, alto: f32) {
    // SAFETY: ventana propia.
    unsafe {
        let ppp = GetDpiForWindow(ventana);
        let borde = GetSystemMetricsForDpi(SM_CXFRAME, ppp) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, ppp);
        let mut r = RECT::default();
        let area = area_de_trabajo(ventana);
        if GetWindowRect(ventana, &mut r).is_err() {
            return;
        }
        let al = ((alto * ppp as f32 / 96.0).ceil() as i32 + borde).min(area.bottom - area.top);
        if al == r.bottom - r.top {
            return;
        }
        let arriba = (r.top + (r.bottom - r.top - al) / 2).clamp(area.top, (area.bottom - al).max(area.top));
        let _ = SetWindowPos(ventana, None, r.left, arriba, r.right - r.left, al, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Coordenadas del mensaje, sin escala.
fn punto(l: LPARAM, escala: f32) -> (f32, f32) {
    (f32::from(l.0 as i16) / escala, f32::from((l.0 >> 16) as i16) / escala)
}

fn zona_de_sistema(codigo: usize) -> Option<Zona> {
    match codigo as u32 {
        HTMINBUTTON => Some(Zona::Minimizar),
        HTMAXBUTTON => Some(Zona::Maximizar),
        HTCLOSE => Some(Zona::Cerrar),
        _ => None,
    }
}

extern "system" fn procedimiento(ventana: HWND, mensaje: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: los punteros de los mensajes son los que documenta Windows para cada uno.
    let defecto = || unsafe { DefWindowProcW(ventana, mensaje, w, l) };
    let vigilar = |m: &mut Marco, que: TRACKMOUSEEVENT_FLAGS| {
        if !m.siguiendo {
            m.siguiendo = true;
            let mut t = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: que,
                hwndTrack: ventana,
                dwHoverTime: 0,
            };
            // SAFETY: estructura propia.
            let _ = unsafe { TrackMouseEvent(&mut t) };
        }
    };
    match mensaje {
        // Sin barra de título de Windows: la ventana dibuja la suya. Se conservan los bordes para cambiar el tamaño.
        WM_NCCALCSIZE if w.0 != 0 => {
            // SAFETY: con wParam distinto de 0, lParam es un NCCALCSIZE_PARAMS.
            unsafe {
                let p = &mut *(l.0 as *mut NCCALCSIZE_PARAMS);
                let arriba = p.rgrc[0].top;
                DefWindowProcW(ventana, mensaje, w, l);
                p.rgrc[0].top = arriba;
                if IsZoomed(ventana).as_bool() {
                    let ppp = GetDpiForWindow(ventana);
                    p.rgrc[0].top +=
                        GetSystemMetricsForDpi(SM_CYFRAME, ppp) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, ppp);
                }
            }
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let r = defecto();
            let fija = con(ventana, |a| a.marco.fija) == Some(true);
            if r.0 != HTCLIENT as isize {
                return if fija { LRESULT(HTBORDER as isize) } else { r };
            }
            let mut p = POINT {
                x: i32::from(l.0 as i16),
                y: i32::from((l.0 >> 16) as i16),
            };
            // SAFETY: ventana propia.
            let ampliada = unsafe {
                let _ = ScreenToClient(ventana, &mut p);
                IsZoomed(ventana).as_bool()
            };
            let codigo = con(ventana, |a| {
                let m = &a.marco;
                let (x, y) = (p.x as f32 / m.escala, p.y as f32 / m.escala);
                match m.en(x, y) {
                    _ if y < 5.0 && !ampliada && !fija => HTTOP,
                    Some((Zona::Minimizar, _)) => HTMINBUTTON,
                    Some((Zona::Maximizar, _)) => HTMAXBUTTON,
                    Some((Zona::Cerrar, _)) => HTCLOSE,
                    None if y < ALTO_TITULO => HTCAPTION,
                    _ => HTCLIENT,
                }
            });
            LRESULT(codigo.unwrap_or(HTCLIENT) as isize)
        }
        WM_NCMOUSEMOVE => {
            con(ventana, |a| {
                let m = &mut a.marco;
                let z = zona_de_sistema(w.0);
                if m.encima != z {
                    m.encima = z;
                    m.repintar();
                }
                vigilar(m, TME_LEAVE | TME_NONCLIENT);
            });
            defecto()
        }
        WM_NCMOUSELEAVE | WM_MOUSELEAVE => {
            con(ventana, Abierta::salir_raton);
            LRESULT(0)
        }
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if zona_de_sistema(w.0).is_some() => {
            con(ventana, |a| {
                a.marco.pulsada = zona_de_sistema(w.0);
                a.marco.encima = a.marco.pulsada;
                a.marco.repintar();
            });
            LRESULT(0)
        }
        WM_NCLBUTTONUP if zona_de_sistema(w.0).is_some() => {
            con(ventana, |a| {
                if let Some(z) = a.marco.pulsada.take()
                    && Some(z) == zona_de_sistema(w.0)
                {
                    a.activar(z);
                }
                a.marco.repintar();
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            con(ventana, |a| {
                vigilar(&mut a.marco, TME_LEAVE);
                let (x, y) = punto(l, a.marco.escala);
                a.mover_raton(x, y);
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            // SAFETY: ventana propia.
            unsafe { SetCapture(ventana) };
            con(ventana, |a| {
                let (x, y) = punto(l, a.marco.escala);
                a.pulsar(x, y);
            });
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            con(ventana, |a| {
                let (x, y) = punto(l, a.marco.escala);
                a.pulsar(x, y);
                if let Some(Zona::Campo(i)) = a.marco.pulsada {
                    a.marco.campos[i].campo.todo();
                    a.marco.pulsada = None;
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            // SAFETY: suelta la captura de WM_LBUTTONDOWN.
            let _ = unsafe { ReleaseCapture() };
            con(ventana, |a| {
                let (x, y) = punto(l, a.marco.escala);
                a.soltar(x, y);
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            con(ventana, |a| a.rueda(f32::from((w.0 >> 16) as i16) / 120.0));
            LRESULT(0)
        }
        WM_SETCURSOR if (l.0 & 0xFFFF) as u32 == HTCLIENT => {
            let cursor = match con(ventana, |a| a.marco.pulsada.or(a.marco.encima)).flatten() {
                Some(Zona::Campo(_)) => IDC_IBEAM,
                Some(Zona::Borde(_)) => IDC_SIZEWE,
                _ => IDC_ARROW,
            };
            // SAFETY: cursores del sistema.
            unsafe {
                if let Ok(c) = LoadCursorW(None, cursor) {
                    SetCursor(Some(c));
                }
            }
            LRESULT(1)
        }
        WM_KEYDOWN => {
            let usada = con(ventana, |a| {
                let usada = a.pulsar_tecla(VIRTUAL_KEY(w.0 as u16));
                a.marco.repintar();
                usada
            });
            if usada == Some(true) {
                LRESULT(0)
            } else {
                defecto()
            }
        }
        // Sin menú de sistema, Alt+F4 no siempre lo atiende Windows.
        WM_SYSKEYDOWN if w.0 == usize::from(VK_F4.0) => {
            con(ventana, |a| a.marco.cerrar());
            LRESULT(0)
        }
        WM_CHAR => {
            let unidad = w.0 as u16;
            let unidades = MEDIO.with(|m| {
                let antes = m.borrow_mut().take();
                if (0xD800..0xDC00).contains(&unidad) {
                    *m.borrow_mut() = Some(unidad);
                    return Vec::new();
                }
                antes.into_iter().chain([unidad]).collect()
            });
            // Las teclas de control (Entrar, Retroceso, Ctrl+letra) ya se han tratado en WM_KEYDOWN.
            if unidad >= 32 && unidad != 127 && !unidades.is_empty() {
                con(ventana, |a| a.escribir(&String::from_utf16_lossy(&unidades)));
            }
            LRESULT(0)
        }
        WM_TIMER => {
            con(ventana, |a| a.temporizador(w.0));
            LRESULT(0)
        }
        WM_RECADO => {
            con(ventana, Abierta::recoger);
            accesible::avisar_estado(ventana);
            LRESULT(0)
        }
        WM_FOCO => {
            accesible::avisar_foco(ventana);
            LRESULT(0)
        }
        WM_PULSAR => {
            con(ventana, |a| {
                if let Some(z) = a.marco.pendiente.take() {
                    a.activar(z);
                }
            });
            LRESULT(0)
        }
        WM_PAINT => {
            let mut p = PAINTSTRUCT::default();
            // SAFETY: pareja BeginPaint/EndPaint; el dibujo va aparte, con Direct2D.
            unsafe {
                BeginPaint(ventana, &mut p);
                let _ = EndPaint(ventana, &p);
            }
            let pedido = con(ventana, |a| {
                a.pintar();
                a.marco.alto_pedido.take()
            });
            // Fuera de `con`: cambiar el tamaño manda otros mensajes a esta misma ventana.
            if let Some(alto) = pedido.flatten() {
                ajustar_alto(ventana, alto);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            con(ventana, Abierta::medir_ventana);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            // SAFETY: lParam es el RECT que propone Windows para la escala nueva.
            unsafe {
                let r = &*(l.0 as *const RECT);
                let _ = SetWindowPos(
                    ventana,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            con(ventana, Abierta::medir_ventana);
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let (an, al) = con(ventana, |a| a.marco.minimo).unwrap_or_default();
            // SAFETY: lParam es un MINMAXINFO.
            unsafe {
                let e = GetDpiForWindow(ventana) as f32 / 96.0;
                let m = &mut *(l.0 as *mut MINMAXINFO);
                m.ptMinTrackSize = POINT {
                    x: (an * e) as i32,
                    y: (al * e) as i32,
                };
            }
            LRESULT(0)
        }
        // Cambio entre claro y oscuro o del color de énfasis.
        WM_SETTINGCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED => {
            con(ventana, |a| a.marco.cambiar_tema());
            defecto()
        }
        WM_GETOBJECT => accesible::responder(ventana, w, l).unwrap_or_else(defecto),
        // El instalador pide a los programas abiertos que se cierren así.
        WM_ENDSESSION if w.0 != 0 => {
            // SAFETY: ventana propia.
            let _ = unsafe { DestroyWindow(ventana) };
            LRESULT(0)
        }
        WM_CLOSE => {
            // La que estaba bloqueada se activa antes de cerrar esta: si no, Windows pondría delante otro programa.
            if let Some(d) = con(ventana, |a| a.marco.bloqueada).flatten() {
                // SAFETY: ventana propia.
                let _ = unsafe { EnableWindow(d, true) };
            }
            defecto()
        }
        WM_DESTROY => {
            accesible::desconectar(ventana);
            let quedan = VENTANAS.with(|v| {
                let mut v = v.borrow_mut();
                let quitada = v.remove(&(ventana.0 as isize));
                let n = v.len();
                drop(v);
                drop(quitada);
                n
            });
            if quedan == 0 {
                // SAFETY: termina el bucle de mensajes de este hilo.
                unsafe { PostQuitMessage(0) };
            }
            LRESULT(0)
        }
        _ => defecto(),
    }
}
