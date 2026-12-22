//! El primer inicio: comprobar lo necesario, elegir si se quiere el agente junto al reloj y aplicarlo.

use serde_json::{Value, json};
use windows::Win32::Foundation::HWND;
use windows::core::Result;

use crate::ajustes;
use crate::configuracion;
use crate::lienzo::{Caja, Lado, Letra, Lienzo};
use crate::marco::{self, ALTO_TITULO, Accion, Estilo, Forma, Marco, Vista, Zona};
use crate::motor::Motor;
use crate::principal;
use crate::recado::{Envio, Pregunta, Recado, Respuesta, Situacion};
use crate::registro;
use crate::util;

const MARGEN: f32 = 28.0;

const CON_AGENTE: usize = 0;
const SOLO_APLICACION: usize = 1;
const VULNERABILIDADES: usize = 2;

#[derive(Clone, Copy, PartialEq)]
enum Paso {
    Requisitos,
    Modo,
    Listo,
}

struct Requisito {
    nombre: String,
    situacion: Situacion,
    detalle: String,
}

struct Inicio {
    paso: Paso,
    requisitos: Vec<Requisito>,
    /// Los requisitos se están comprobando o instalando.
    ocupado: bool,
    faltan: bool,
    se_puede_instalar: bool,
    subtitulo: String,
    /// Título y texto del último paso.
    resultado: (&'static str, String),
}

pub fn abrir() -> Result<HWND> {
    let forma = Forma {
        titulo: "Configurar WinGestor".into(),
        tamano: (640.0, 560.0),
        minimo: (0.0, 0.0),
        fija: true,
        duena: None,
        bloquea: false,
    };
    marco::abrir(forma, |m| {
        let agente = configuracion::arranca_agente();
        m.casillas = vec![agente, !agente, ajustes::leer().vulnerabilidades];
        let mut v = Inicio {
            paso: Paso::Requisitos,
            requisitos: Vec::new(),
            ocupado: false,
            faltan: true,
            se_puede_instalar: false,
            subtitulo: String::new(),
            resultado: ("", String::new()),
        };
        v.comprobar(m, false);
        Box::new(v)
    })
}

fn situacion(estado: &str) -> Situacion {
    match estado {
        "bien" => Situacion::Bien,
        "falta" => Situacion::Falta,
        "opcional" => Situacion::FaltaOpcional,
        "instalando" => Situacion::Instalando,
        "fallo" => Situacion::Fallo,
        _ => Situacion::Comprobando,
    }
}

fn icono(s: Situacion) -> &'static str {
    match s {
        Situacion::Bien => "✅",
        Situacion::Falta | Situacion::Fallo => "❌",
        Situacion::FaltaOpcional => "➖",
        Situacion::Comprobando | Situacion::Instalando => "⏳",
    }
}

/// Pide los requisitos al motor y va contando cómo está cada uno.
fn pedir_requisitos(envio: &Envio, instalar: bool) {
    let r = Motor::compartido().and_then(|m| {
        m.pedir("requisitos", json!({ "Instalar": instalar }), &mut |e| {
            let texto = |campo: &str| e[campo].as_str().unwrap_or_default().to_owned();
            if e["Tipo"] == "requisito" {
                envio.mandar(Recado::Requisito {
                    indice: e["Indice"].as_u64().unwrap_or(0) as usize,
                    nombre: texto("Nombre"),
                    situacion: situacion(&texto("Estado")),
                    detalle: texto("Detalle"),
                });
            }
        })
    });
    let tienda = r.as_ref().map(|f| f["Tienda"].clone()).unwrap_or(Value::Null);
    envio.mandar(Recado::Requisitos(r));
    if let (Some(nombre), Some(pagina)) = (tienda["Nombre"].as_str(), tienda["Pagina"].as_str()) {
        let p = Pregunta {
            titulo: "Hay que instalar algo a mano".into(),
            texto: format!("Falta «{nombre}» y hay que instalarlo a mano.\n\n¿Abrir su página en Microsoft Store?"),
            principal: Some("Abrir Microsoft Store".into()),
            secundaria: None,
            cerrar: "Ahora no".into(),
        };
        if envio.preguntar(p) == Respuesta::Principal {
            marco::abrir_con_windows(pagina);
        }
    }
}

impl Inicio {
    fn comprobar(&mut self, m: &Marco, instalar: bool) {
        self.ocupado = true;
        self.se_puede_instalar = false;
        self.subtitulo = "Comprobando lo necesario".into();
        let envio = m.envio.clone();
        std::thread::spawn(move || pedir_requisitos(&envio, instalar));
    }

    fn aplicar(&mut self, m: &mut Marco) {
        let agente = m.casillas[CON_AGENTE];
        configuracion::guardar_primer_inicio(agente, m.casillas[VULNERABILIDADES]);
        let arrancado = if agente { configuracion::arrancar_agente() } else { Ok(()) };
        registro::escribir(&format!(
            "Configuración inicial de WinGestor {} (agente: {})",
            util::VERSION,
            if agente { "sí" } else { "no" }
        ));
        self.resultado = match (agente, arrancado) {
            (_, Err(e)) => ("No se ha podido aplicar la configuración", e.to_string()),
            (true, _) => (
                "Listo",
                "El icono de WinGestor ya está junto al reloj y arrancará con Windows.".into(),
            ),
            (false, _) => ("Listo", "WinGestor está listo. Lo encontrarás en el menú Inicio.".into()),
        };
        self.paso = Paso::Listo;
        m.foco = Zona::Boton(Accion::Siguiente);
    }

    fn cabecera(&self) -> (String, String) {
        match self.paso {
            Paso::Requisitos => (
                format!("Configurar WinGestor {}", util::VERSION),
                format!("Paso 1 de 3 · {}", self.subtitulo),
            ),
            Paso::Modo => (
                "¿Cómo quieres usarlo?".into(),
                "Paso 2 de 3 · Se puede cambiar después desde el icono del reloj".into(),
            ),
            Paso::Listo => (
                self.resultado.0.into(),
                format!("WinGestor {} está configurado", util::VERSION),
            ),
        }
    }

    fn dibujar_requisitos(&self, m: &mut Marco, l: &Lienzo, mut y: f32) {
        let t = m.tema;
        let letras = m.letras.clone();
        let (x, an) = (MARGEN + 32.0, m.an - 2.0 * MARGEN - 32.0);
        for r in &self.requisitos {
            let arriba = y;
            let c = Caja::new(MARGEN, y - 1.0, 24.0, 22.0);
            l.texto(&letras, icono(r.situacion), c, Letra::Normal, t.texto, Lado::Izquierda);
            y += m.parrafo(l, &r.nombre, x, y, an, Letra::ParrafoSemi, t.texto);
            y += m.parrafo(l, &r.detalle, x, y, an, Letra::Parrafo, t.texto2);
            let c = Caja::new(MARGEN, arriba, m.an - 2.0 * MARGEN, y - arriba);
            m.aviso(c, &format!("{}: {}", r.nombre, r.detalle));
            y += 12.0;
        }
    }
}

impl Vista for Inicio {
    fn dibujar(&mut self, m: &mut Marco, l: &Lienzo) {
        let t = m.tema;
        let letras = m.letras.clone();
        let (titulo, subtitulo) = self.cabecera();
        let y = ALTO_TITULO + 4.0;
        l.logo(Caja::new(MARGEN, y, 48.0, 48.0));
        let (x, an) = (MARGEN + 64.0, m.an - 2.0 * MARGEN - 64.0);
        let c = Caja::new(x, y, an, 28.0);
        l.texto(&letras, &titulo, c, Letra::Grande, t.texto, Lado::Izquierda);
        let c = Caja::new(x, y + 29.0, an, 19.0);
        l.texto(&letras, &subtitulo, c, Letra::Normal, t.texto2, Lado::Izquierda);
        m.zona(Caja::new(x, y, an, 48.0), Zona::Estado, true, &format!("{titulo}. {subtitulo}"));

        let y = y + 72.0;
        let (x, an) = (MARGEN, m.an - 2.0 * MARGEN);
        match self.paso {
            Paso::Requisitos => self.dibujar_requisitos(m, l, y),
            Paso::Modo => {
                let mut y = y;
                for (i, titulo, detalle) in [
                    (
                        CON_AGENTE,
                        "Aplicación + actualizaciones automáticas (recomendado)",
                        "Un icono junto al reloj comprueba cada hora y actualiza en segundo plano. Si un programa está \
                         abierto, te pregunta si reiniciarlo ahora o más tarde. Se configura desde ese icono.",
                    ),
                    (
                        SOLO_APLICACION,
                        "Solo la aplicación",
                        "Abres WinGestor cuando quieras y actualizas a mano.",
                    ),
                ] {
                    y += m.casilla(l, x, y, an, i, titulo, detalle, true, true) + 14.0;
                }
                let nota = "Al abrir la ventana, Windows te pedirá permiso una vez para actualizar los programas \
                            instalados para todo el equipo.";
                y += 10.0;
                let al = m.parrafo(l, nota, x, y, an, Letra::Parrafo, t.texto2);
                m.aviso(Caja::new(x, y, an, al), nota);
                y += al + 22.0;
                y += m.parrafo(l, "Privacidad", x, y, an, Letra::ParrafoSemi, t.texto) + 4.0;
                let nota = "WinGestor no recoge datos tuyos. Consulta los repositorios de tus programas y GitHub para \
                            saber qué versiones hay, y además:";
                let al = m.parrafo(l, nota, x, y, an, Letra::Parrafo, t.texto2);
                m.aviso(Caja::new(x, y, an, al), nota);
                y += al + 10.0;
                m.casilla(
                    l,
                    x,
                    y,
                    an,
                    VULNERABILIDADES,
                    "Avisar de las vulnerabilidades conocidas",
                    "Envía a OSV.dev (de Google) los nombres y versiones de los módulos de Python y npm que tengan una \
                     actualización.",
                    false,
                    true,
                );
            }
            Paso::Listo => {
                let texto = &self.resultado.1;
                let al = m.parrafo(l, texto, x, y + 8.0, an, Letra::Parrafo, t.texto);
                m.aviso(Caja::new(x, y + 8.0, an, al), texto);
            }
        }

        let y = m.al - 56.0;
        if self.paso == Paso::Requisitos && self.se_puede_instalar {
            m.boton(l, MARGEN, y, Accion::InstalarFaltan, Estilo::Normal, !self.ocupado);
        }
        let siguiente = match self.paso {
            Paso::Requisitos => "Siguiente",
            Paso::Modo => "Terminar",
            Paso::Listo => "Abrir WinGestor",
        };
        let cancelar = m.ancho_boton(Accion::Cancelar, Accion::Cancelar.nombre());
        let mut x = m.an - MARGEN - m.ancho_boton(Accion::Siguiente, siguiente);
        if self.paso != Paso::Listo {
            x -= cancelar + 8.0;
        }
        if self.paso == Paso::Modo {
            let atras = m.ancho_boton(Accion::Atras, Accion::Atras.nombre());
            m.boton(l, x - atras - 8.0, y, Accion::Atras, Estilo::Normal, true);
        }
        let puede = self.paso != Paso::Requisitos || !(self.ocupado || self.faltan);
        x = m.boton_con(l, x, y, Accion::Siguiente, siguiente, Estilo::Principal, puede) + 8.0;
        if self.paso != Paso::Listo {
            m.boton(l, x, y, Accion::Cancelar, Estilo::Normal, true);
        }
    }

    fn activar(&mut self, m: &mut Marco, a: Accion) {
        match (a, self.paso) {
            (Accion::Cancelar, _) => m.cerrar(),
            (Accion::Atras, _) => self.paso = Paso::Requisitos,
            (Accion::InstalarFaltan, _) => self.comprobar(m, true),
            (Accion::Siguiente, Paso::Requisitos) => self.paso = Paso::Modo,
            (Accion::Siguiente, Paso::Modo) => self.aplicar(m),
            (Accion::Siguiente, Paso::Listo) => match principal::abrir() {
                Ok(_) => m.cerrar(),
                Err(e) => m.informar("No se pudo abrir la ventana", &e.message()),
            },
            _ => {}
        }
    }

    fn cambiado(&mut self, m: &mut Marco, z: Zona) {
        // Son excluyentes: pulsar una apaga la otra (y pulsar la elegida no la apaga).
        if let Zona::Casilla(elegida @ (CON_AGENTE | SOLO_APLICACION)) = z {
            for (i, c) in m.casillas.iter_mut().enumerate().take(2) {
                *c = i == elegida;
            }
        }
    }

    fn recado(&mut self, m: &mut Marco, r: Recado) {
        match r {
            Recado::Requisito {
                indice,
                nombre,
                situacion,
                detalle,
            } => {
                let r = Requisito {
                    nombre,
                    situacion,
                    detalle,
                };
                match self.requisitos.get_mut(indice) {
                    Some(sitio) => *sitio = r,
                    None => self.requisitos.push(r),
                }
            }
            Recado::Requisitos(Ok(fin)) => {
                self.ocupado = false;
                self.faltan = fin["Faltan"] == true;
                self.se_puede_instalar = fin["SePuedeInstalar"] == true;
                self.subtitulo = match (self.faltan, fin["AMano"] == true) {
                    (false, _) => "Todo lo necesario está instalado",
                    (true, true) => "Falta algo que hay que instalar a mano (ver abajo)",
                    (true, false) => "Falta algo: pulsa «Instalar lo que falta»",
                }
                .into();
                if !self.faltan {
                    m.foco = Zona::Boton(Accion::Siguiente);
                }
            }
            Recado::Requisitos(Err(e)) => {
                self.ocupado = false;
                self.subtitulo = format!("No se ha podido comprobar: {e}");
            }
            _ => {}
        }
    }
}
