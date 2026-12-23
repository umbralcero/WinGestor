//! Elegir, probar y guardar el proveedor de IA que revisa las actualizaciones.

use serde_json::json;
use windows::Win32::Foundation::HWND;
use windows::core::Result;

use crate::ajustes;
use crate::configuracion::{self, ANTHROPIC, CLAUDE_CODE, COMPATIBLE, DIRECCION, Ia, PROVEEDORES, SIN_IA};
use crate::lienzo::{Caja, Lado, Letra, Lienzo};
use crate::marco::{self, ALTO_TITULO, Accion, CHEVRON, Cuadro, Estilo, Forma, Lista, Marco, Vista, Zona};
use crate::motor::Motor;
use crate::recado::{Envio, Recado};
use crate::registro;

const MARGEN: f32 = 28.0;
/// Los botones de abajo, siempre a la vista.
const PIE: f32 = 76.0;

const DIRECCION_: usize = 0;
const MODELO: usize = 1;
const MODELO_PROGRAMAS: usize = 2;
const CLAVE: usize = 3;
const LIMITE: usize = 4;

/// Los del desplegable, como se guardan en `settings.json`.
const IDIOMAS: [Option<&str>; 3] = [None, Some("es"), Some("en")];
const TODAS: usize = 0;
const A_FONDO: usize = 1;
const APLICAR: usize = 2;
const VER_CODIGO: usize = 3;
const VULNERABILIDADES: usize = 4;

struct AjustesIa {
    antes: Ia,
    ayuda: &'static str,
    consumo: String,
    estado: String,
    probando: bool,
    desplazado: f32,
    maximo: f32,
    /// A quién avisar cuando se guarde.
    duena: Option<Envio>,
}

/// Abre la ventana, encima de la que la pide (y bloqueándola) si la hay.
pub fn abrir(duena: Option<&Marco>) -> Result<HWND> {
    let forma = Forma {
        titulo: t!("Revisión con IA", "AI review").into(),
        tamano: (620.0, 700.0),
        minimo: (0.0, 0.0),
        fija: true,
        duena: duena.map(|m| m.ventana),
        bloquea: true,
    };
    let aviso = duena.map(|m| m.envio.clone());
    marco::abrir(forma, |m| {
        let ia = Ia::leer();
        let cuadro = |nombre, texto: &str| {
            let mut c = Cuadro {
                nombre,
                ..Cuadro::default()
            };
            c.poner(texto);
            c
        };
        m.listas = vec![Lista {
            nombre: t!("Proveedor", "Provider"),
            opciones: vec![
                t!("Sin IA", "No AI"),
                t!(
                    "Claude Code instalado en este equipo (tu suscripción)",
                    "Claude Code installed on this PC (your subscription)"
                ),
                t!("API de Anthropic (clave propia)", "Anthropic API (your own key)"),
                t!(
                    "Compatible con OpenAI (Ollama, LM Studio, servidor propio…)",
                    "OpenAI-compatible (Ollama, LM Studio, your own server…)"
                ),
            ],
            elegida: ia.proveedor,
        }];
        let idioma = ajustes::idioma();
        m.listas.push(Lista {
            nombre: t!("Idioma", "Language"),
            opciones: vec![t!("El de Windows", "Same as Windows"), "Español", "English"],
            elegida: IDIOMAS.iter().position(|i| *i == idioma.as_deref()).unwrap_or(0),
        });
        m.campos = vec![
            cuadro(t!("Dirección del servicio", "Service address"), &ia.direccion),
            cuadro(t!("Modelo", "Model"), &ia.modelo),
            cuadro(t!("Modelo para programas", "Model for programs"), &ia.modelo_programas_efectivo()),
            cuadro(t!("Clave de API", "API key"), ""),
            cuadro(t!("Revisiones como mucho al día", "Maximum reviews per day"), &ia.limite.to_string()),
        ];
        m.campos[DIRECCION_].indicacion = DIRECCION.into();
        m.campos[CLAVE].secreto = true;
        m.campos[LIMITE].numero = true;
        m.casillas = vec![ia.todas, ia.a_fondo, ia.aplicar_si_segura, ia.ver_codigo, ajustes::leer().vulnerabilidades];
        m.foco = Zona::Lista(0);
        let mut v = AjustesIa {
            antes: ia,
            ayuda: "",
            consumo: configuracion::consumo(),
            estado: String::new(),
            probando: false,
            desplazado: 0.0,
            maximo: 0.0,
            duena: aviso,
        };
        v.proveedor_cambiado(m);
        Box::new(v)
    })
}

impl AjustesIa {
    fn proveedor_cambiado(&mut self, m: &mut Marco) {
        let p = m.listas[0].elegida;
        m.campos[CLAVE].indicacion = if configuracion::hay_clave(p) {
            t!("•••••••• (guardada)", "•••••••• (saved)").into()
        } else {
            String::new()
        };
        m.campos[MODELO].indicacion = match Ia::modelo_por_defecto(p) {
            "" => t!("el que tenga configurado Claude Code", "whichever Claude Code is set to use").into(),
            modelo => modelo.into(),
        };
        // El modelo automático de programas de un proveedor no vale para otro.
        if matches!(
            m.campos[MODELO_PROGRAMAS].campo.texto().trim(),
            "sonnet" | "claude-sonnet-5-5"
        ) {
            let automatico = Ia {
                modelo_programas: None,
                ..self.formulario(m)
            };
            m.campos[MODELO_PROGRAMAS].poner(&automatico.modelo_programas_efectivo());
        }
        self.ayuda = match p {
            CLAUDE_CODE if configuracion::hay_claude_code() => {
                t!(
                    "Usa «claude -p» en modo restringido, con tu sesión (modelo: «opus», «sonnet» o vacío). Si \
                     caduca, ejecuta «claude» en un terminal y escribe /login.",
                    "Uses “claude -p” in restricted mode, with your session (model: “opus”, “sonnet” or empty). If it \
                     expires, run “claude” in a terminal and type /login."
                )
            }
            CLAUDE_CODE => t!("No se encuentra Claude Code en este equipo.", "Claude Code was not found on this PC."),
            ANTHROPIC => t!(
                "Se cobra por uso en tu cuenta de la consola de Anthropic (console.anthropic.com).",
                "Billed by usage to your Anthropic Console account (console.anthropic.com)."
            ),
            COMPATIBLE => {
                t!(
                    "Gratis si el modelo es tuyo (p. ej. Ollama en este equipo o en un servidor de tu red). Menos \
                     preciso que Claude.",
                    "Free if you run the model yourself (e.g. Ollama on this PC or on a server on your network). Less \
                     accurate than Claude."
                )
            }
            _ => t!(
                "Las versiones mayores solo se proponen; nunca se aplican solas.",
                "Major versions are only suggested; they are never applied automatically."
            ),
        };
    }

    fn formulario(&self, m: &Marco) -> Ia {
        let texto = |i: usize| m.campos[i].campo.texto().trim().to_owned();
        let direccion = texto(DIRECCION_);
        Ia {
            proveedor: m.listas[0].elegida,
            modelo: texto(MODELO),
            modelo_programas: Some(texto(MODELO_PROGRAMAS)),
            limite: texto(LIMITE).parse().unwrap_or(0).min(1000),
            direccion: if direccion.is_empty() {
                DIRECCION.into()
            } else {
                direccion
            },
            aplicar_si_segura: m.casillas[APLICAR],
            ver_codigo: m.casillas[VER_CODIGO],
            todas: m.casillas[TODAS],
            a_fondo: m.casillas[A_FONDO],
        }
    }

    /// Guarda la clave si se ha escrito una; vacía se conserva la que hubiera.
    fn guardar_clave(&mut self, m: &Marco) -> bool {
        let p = m.listas[0].elegida;
        let clave = m.campos[CLAVE].campo.texto();
        if !matches!(p, ANTHROPIC | COMPATIBLE) || clave.trim().is_empty() {
            return true;
        }
        match configuracion::guardar_clave(p, &clave) {
            Ok(()) => true,
            Err(e) => {
                self.poner_estado(format!("❌ {e}"));
                false
            }
        }
    }

    fn poner_estado(&mut self, texto: String) {
        self.estado = texto;
        // Al final: ahí es donde se lee.
        self.desplazado = f32::MAX;
    }

    fn probar(&mut self, m: &mut Marco) {
        if !self.guardar_clave(m) {
            return;
        }
        self.probando = true;
        self.poner_estado(t!(
            "Probando… (puede tardar unos segundos)",
            "Testing… (this may take a few seconds)"
        ).into());
        let (envio, ia) = (m.envio.clone(), self.formulario(m).json());
        std::thread::spawn(move || {
            // Un motor propio: esta ventana también se abre sola, desde el menú del icono.
            let r = Motor::lanzar().and_then(|m| m.pedir("probar-ia", json!({ "Ajustes": ia }), &mut |_| {}));
            envio.mandar(Recado::Estado(
                0,
                match r {
                    Ok(fin) => format!("✅ {}", fin["Texto"].as_str().unwrap_or_default()),
                    Err(e) => format!("❌ {e}"),
                },
            ));
        });
    }

    fn guardar(&mut self, m: &mut Marco) {
        if !self.guardar_clave(m) {
            return;
        }
        let ia = self.formulario(m);
        ia.guardar();
        ajustes::cambiar(ajustes::VULNERABILIDADES, m.casillas[VULNERABILIDADES].into());
        ajustes::elegir_idioma(IDIOMAS[m.listas[1].elegida]);
        if ia.proveedor != self.antes.proveedor || ia.modelo_efectivo() != self.antes.modelo_efectivo() {
            configuracion::olvidar_veredictos();
        }
        let texto = tf!(
            "Configuración: IA {} {}", "Settings: AI {} {}",
            PROVEEDORES[ia.proveedor],
            ia.modelo_efectivo()
        );
        registro::escribir(texto.trim_end());
        if let Some(d) = &self.duena {
            d.mandar(Recado::AjustesIa);
        }
        m.cerrar();
    }

    /// Todo lo que se desplaza, desde `y`; devuelve dónde acaba.
    fn contenido(&self, m: &mut Marco, l: &Lienzo, mut y: f32) -> f32 {
        let t = m.tema;
        let p = m.listas[0].elegida;
        let (x, an) = (MARGEN, m.an - 2.0 * MARGEN);
        let texto = |m: &mut Marco, y: f32, texto: &str, letra: Letra, color| {
            let al = m.parrafo(l, texto, x, y, an, letra, color);
            if letra != Letra::ParrafoSemi {
                m.aviso(Caja::new(x, y, an, al), texto);
            }
            y + al
        };

        y = texto(
            m,
            y,
            t!(
                "La IA revisa cada actualización en segundo plano (qué cambia, qué paquetes dependen de ella y cómo \
                 la usan tus proyectos) y da un veredicto: el agente aplica solo lo que ella da por seguro. Nunca \
                 puede ejecutar ni cambiar nada. Las bloqueadas (⛔) nunca se aplican.",
                "The AI reviews each update in the background (what changes, which packages depend on it and how your \
                 projects use it) and gives a verdict: the agent only applies what the AI considers safe. The AI can \
                 never run or change anything. Blocked updates (⛔) are never applied."
            ),
            Letra::Parrafo,
            t.texto2,
        );
        y = texto(m, y + 18.0, t!("Proveedor", "Provider"), Letra::ParrafoSemi, t.texto) + 6.0;
        m.lista(l, Caja::new(x, y, an, 36.0), 0);
        y = texto(m, y + 42.0, self.ayuda, Letra::Parrafo, t.texto2);

        let campo = |m: &mut Marco, y: f32, titulo: &str, i: usize| {
            let y = texto(m, y, titulo, Letra::ParrafoSemi, t.texto) + 6.0;
            m.cuadro(l, Caja::new(x, y, an, 36.0), i);
            y + 36.0
        };
        if p == COMPATIBLE {
            y = campo(m, y + 14.0, t!("Dirección del servicio", "Service address"), DIRECCION_);
        }
        if p != SIN_IA {
            y = campo(m, y + 14.0, t!("Modelo", "Model"), MODELO);
            y = campo(m, y + 10.0, t!("Modelo para programas", "Model for programs"), MODELO_PROGRAMAS);
            y = texto(
                m,
                y + 6.0,
                t!(
                    "Con los programas (winget, Store) la IA solo resume las notas de versión, sin leer tu código: un \
                     modelo más barato basta. Vacío = el mismo de arriba.",
                    "For programs (winget, Store) the AI only summarizes the release notes, without reading your \
                     code: a cheaper model is enough. Empty = same as above."
                ),
                Letra::Nota,
                t.texto2,
            );
        }
        if matches!(p, ANTHROPIC | COMPATIBLE) {
            let titulo = if p == COMPATIBLE {
                t!("Clave de API (opcional; Ollama no la necesita)", "API key (optional; Ollama does not need one)")
            } else {
                t!("Clave de API", "API key")
            };
            y = campo(m, y + 14.0, titulo, CLAVE);
            y = texto(
                m,
                y + 6.0,
                t!(
                    "Se guarda cifrada con tu sesión de Windows (DPAPI): solo tú, en este equipo, puedes leerla. \
                     Déjala vacía para conservar la que ya hay.",
                    "Stored encrypted with your Windows account (DPAPI): only you, on this PC, can read it. Leave it \
                     empty to keep the current one."
                ),
                Letra::Parrafo,
                t.texto2,
            );
        }

        y += 18.0;
        for (i, titulo, detalle, activa) in [
            (
                TODAS,
                t!(
                    "Revisar todas las actualizaciones, no solo las versiones mayores (no se aplica nada que la IA no \
                     dé por seguro)",
                    "Review all updates, not just major versions (nothing is applied unless the AI considers it safe)"
                ),
                "",
                p != SIN_IA,
            ),
            (
                A_FONDO,
                t!(
                    "Investigar a fondo (Claude Code): busca en internet y después lee tus proyectos",
                    "Investigate in depth (Claude Code): searches the web and then reads your projects"
                ),
                t!(
                    "Dos sesiones separadas: la que busca en internet no puede leer tus archivos, y la que lee tus \
                     proyectos no tiene red. Tarda más y gasta más de tu suscripción.",
                    "Two separate sessions: the one that searches the web cannot read your files, and the one that \
                     reads your projects has no network access. It takes longer and uses more of your subscription."
                ),
                p == CLAUDE_CODE,
            ),
            (
                APLICAR,
                t!(
                    "Si la IA dice que una versión mayor es segura, aplicarla sola (con la vuelta atrás de siempre)",
                    "If the AI says a major version is safe, apply it automatically (with the usual rollback)"
                ),
                "",
                p != SIN_IA,
            ),
            (
                VER_CODIGO,
                t!(
                    "Dejar que la IA vea el código de mis proyectos que usa el paquete",
                    "Let the AI see the code in my projects that uses the package"
                ),
                "",
                p != SIN_IA,
            ),
        ] {
            y += m.casilla(l, x, y, an, i, titulo, detalle, false, activa) + 10.0;
        }

        y = texto(m, y + 8.0, t!(
            "Revisiones como mucho al día",
            "Maximum reviews per day"
        ), Letra::ParrafoSemi, t.texto) + 6.0;
        let numero = Caja::new(x, y, 160.0, 36.0);
        m.cuadro(l, numero, LIMITE);
        for (a, x, arriba) in [
            (Accion::Mas, numero.derecha() - 62.0, true),
            (Accion::Menos, numero.derecha() - 32.0, false),
        ] {
            let c = Caja::new(x, y + 4.0, 28.0, 28.0);
            let z = Zona::Boton(a);
            m.zona(c, z, true, a.nombre());
            if m.sobre(z) {
                l.relleno(c, 4.0, t.sutil);
            }
            let flecha = || l.texto(&m.letras, CHEVRON, c, Letra::IconoPequeno, t.texto2, Lado::Centro);
            if arriba {
                l.girado(c.x + 14.0, c.y + 14.0, flecha);
            } else {
                flecha();
            }
        }
        y = texto(
            m,
            y + 42.0,
            t!(
                "El agente no revisa más al día (0 = sin límite); lo que falta espera a mañana. «Revisar con IA» en \
                 la ventana no se para por el límite.",
                "The agent stops at this number each day (0 = no limit); the rest waits until tomorrow. “Review with \
                 AI” in the window ignores the limit."
            ),
            Letra::Nota,
            t.texto2,
        );

        y = texto(m, y + 18.0, t!("Consumo", "Usage"), Letra::ParrafoSemi, t.texto) + 6.0;
        y = texto(m, y, &self.consumo, Letra::Parrafo, t.texto2);
        y = texto(
            m,
            y + 4.0,
            t!(
                "Coste estimado = lo que costaría por la API; con tu suscripción de Claude no se cobra aparte. Para \
                 ver cuánto te queda del límite, escribe /usage en «claude».",
                "Estimated cost = what it would cost through the API; with your Claude subscription it is not charged \
                 separately. To see how much of your limit is left, type /usage in “claude”."
            ),
            Letra::Nota,
            t.texto3,
        );
        y = texto(m, y + 18.0, t!("Privacidad", "Privacy"), Letra::ParrafoSemi, t.texto) + 6.0;
        y += m.casilla(
            l,
            x,
            y,
            an,
            VULNERABILIDADES,
            t!(
                "Avisar de las vulnerabilidades conocidas (con o sin IA)",
                "Warn about known vulnerabilities (with or without AI)"
            ),
            t!(
                "Envía a OSV.dev (de Google) los nombres y versiones de los módulos de Python y npm que tengan una \
                 actualización.",
                "Sends OSV.dev (run by Google) the names and versions of the Python and npm modules that have an \
                 update."
            ),
            false,
            true,
        );
        y = texto(m, y + 18.0, t!("Idioma", "Language"), Letra::ParrafoSemi, t.texto) + 6.0;
        m.lista(l, Caja::new(x, y, an, 36.0), 1);
        y = texto(
            m,
            y + 42.0,
            t!(
                "Se aplica del todo al volver a abrir WinGestor.",
                "Fully applied the next time WinGestor is opened."
            ),
            Letra::Nota,
            t.texto2,
        );
        if !self.estado.is_empty() {
            y = texto(m, y + 16.0, &self.estado, Letra::Parrafo, t.texto);
        }
        y
    }
}

impl Vista for AjustesIa {
    fn dibujar(&mut self, m: &mut Marco, l: &Lienzo) {
        let hueco = Caja::new(0.0, ALTO_TITULO, m.an, m.al - ALTO_TITULO - PIE);
        // Al final (poner_estado), también si el final cambia ahora porque hay más texto.
        let al_final = self.desplazado > self.maximo;
        self.desplazado = self.desplazado.clamp(0.0, self.maximo);
        m.recorte = Some(hueco);
        let mut fin = 0.0;
        l.recortado(hueco, || {
            fin = self.contenido(m, l, ALTO_TITULO + 4.0 - self.desplazado);
        });
        m.recorte = None;
        let entero = fin + self.desplazado - ALTO_TITULO;
        let maximo = (entero - hueco.al).max(0.0).round();
        if maximo != self.maximo {
            self.maximo = maximo;
            if al_final {
                self.desplazado = maximo;
            }
            m.repintar();
        }
        if maximo > 0.0 {
            let al = (hueco.al * hueco.al / entero).max(28.0);
            let y = hueco.y + (hueco.al - al) * self.desplazado / maximo;
            m.barra(l, hueco, al, y);
        }
        // La ventana se ajusta a lo que hay dentro.
        let alto = ALTO_TITULO + entero + PIE;
        if (alto - m.al).abs() > 1.0 {
            m.alto_pedido = Some(alto);
        }

        let y = m.al - 56.0;
        let ancho = |a: Accion| m.ancho_boton(a, a.nombre());
        let mut x = m.an - MARGEN - ancho(Accion::Probar) - ancho(Accion::Guardar) - ancho(Accion::Cancelar) - 16.0;
        let puede_probar = m.listas[0].elegida != SIN_IA && !self.probando;
        x = m.boton(l, x, y, Accion::Probar, Estilo::Normal, puede_probar) + 8.0;
        x = m.boton(l, x, y, Accion::Guardar, Estilo::Principal, true) + 8.0;
        m.boton(l, x, y, Accion::Cancelar, Estilo::Normal, true);
    }

    fn activar(&mut self, m: &mut Marco, a: Accion) {
        match a {
            Accion::Probar => self.probar(m),
            Accion::Guardar => self.guardar(m),
            Accion::Cancelar => m.cerrar(),
            Accion::Mas | Accion::Menos => {
                let n = self.formulario(m).limite;
                let n = if a == Accion::Mas {
                    (n + 10).min(1000)
                } else {
                    n.saturating_sub(10)
                };
                m.campos[LIMITE].poner(&n.to_string());
            }
            _ => {}
        }
    }

    fn cambiado(&mut self, m: &mut Marco, z: Zona) {
        if z == Zona::Lista(0) {
            m.campos[CLAVE].poner("");
            self.proveedor_cambiado(m);
        }
    }

    fn entrar(&mut self, m: &mut Marco, _campo: usize) {
        self.guardar(m);
    }

    fn recado(&mut self, _m: &mut Marco, r: Recado) {
        if let Recado::Estado(_, texto) = r {
            self.probando = false;
            self.poner_estado(texto);
        }
    }

    fn desplazar(&mut self, _m: &mut Marco, cuanto: f32) {
        self.desplazado = (self.desplazado + cuanto).clamp(0.0, self.maximo);
    }
}
