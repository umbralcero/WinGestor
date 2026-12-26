//! La ventana principal: lo instalado (con sus actualizaciones) y buscar para instalar.

use windows::Win32::Foundation::HWND;
use windows::core::Result;

use crate::configuracion::{self, Ia, SIN_IA};
use crate::lienzo::{Caja, Letra, Lienzo};
use crate::marco::{self, ALTO_TITULO, Accion, Cuadro, Estilo, Forma, Lista, Marco, Vista, Zona};
use crate::modelo::{self, Encontrado, Paquete};
use crate::recado::{Recado, Veredicto};
use crate::tabla::{Tabla, col, resto};
use crate::tareas::{self, BUSCAR, INSTALADOS, Tareas};
use crate::tema::Color;
use crate::{ajustes, ajustes_ia, historial, registro, util};

const MARGEN: f32 = 16.0;
const FILTRO: &str = "\u{f407}";
fn solo() -> &'static str {
    t!("Solo con actualización", "Updates only")
}
const COLUMNA_ESTADO: usize = 3;

fn falta_agente() -> &'static str {
    t!(
        "El agente de WinGestor ya no arranca con Windows: algo ha borrado su entrada de inicio (otro programa, un \
         limpiador o el antivirus). Sin él no se comprueban las actualizaciones cada hora.",
        "The WinGestor agent no longer starts with Windows: something deleted its startup entry (another program, a \
         cleaner or the antivirus). Without it, updates are not checked every hour."
    )
}

pub struct Principal {
    paquetes: Vec<Paquete>,
    resultados: Vec<Encontrado>,
    estados: [String; 2],
    /// El motor puede actualizar programas de todo el equipo sin pedir permiso cada vez.
    ayudante: bool,
    version_nueva: Option<String>,
    falta_agente: bool,
    /// Se ha pulsado «Revisar con IA» sin tenerla configurada: se revisa al guardar los ajustes.
    revisar_despues: bool,
}

pub fn abrir() -> Result<HWND> {
    let forma = Forma {
        titulo: format!("WinGestor {}", util::VERSION),
        tamano: (1200.0, 720.0),
        minimo: (900.0, 500.0),
        fija: false,
        duena: None,
        bloquea: false,
    };
    marco::abrir(forma, |m| {
        m.campos = vec![
            Cuadro {
                nombre: t!("Filtrar", "Filter"),
                indicacion: t!("Filtrar por nombre, id o editor…", "Name, ID or publisher…").into(),
                icono: Some(FILTRO),
                ..Cuadro::default()
            },
            Cuadro {
                nombre: t!("Buscar programas en winget", "Search for programs in winget"),
                indicacion: t!(
                    "Buscar programas en winget (p. ej. vlc, 7zip, visual studio code)…",
                    "Search for programs in winget (e.g. vlc, 7zip, visual studio code)…"
                ).into(),
                icono: Accion::Buscar.icono(),
                ..Cuadro::default()
            },
        ];
        m.listas = vec![Lista {
            nombre: t!("Origen", "Source"),
            opciones: modelo::fuentes().to_vec(),
            elegida: 0,
        }];
        m.casillas = vec![false];
        let por_nombre = Some((0, false));
        m.tablas = vec![
            Tabla {
                nombre: t!("Programas y módulos instalados", "Installed programs and modules"),
                columnas: vec![
                    resto(t!("Nombre", "Name")),
                    col(t!("Versión", "Version"), 120.0, false),
                    col(t!("Disponible", "Available"), 120.0, true),
                    col(t!("Estado", "Status"), 170.0, false),
                    col(t!("Editor / entorno", "Publisher / environment"), 200.0, false),
                    col(t!("Tamaño", "Size"), 90.0, false),
                    col(t!("Origen", "Source"), 110.0, false),
                ],
                varias: true,
                orden: por_nombre,
                orden_inicial: por_nombre,
                ..Tabla::default()
            },
            Tabla {
                nombre: t!("Resultados de la búsqueda", "Search results"),
                columnas: vec![
                    resto(t!("Nombre", "Name")),
                    col(t!("Id", "ID"), 280.0, false),
                    col(t!("Versión", "Version"), 130.0, false),
                    col(t!("Instalado", "Installed"), 130.0, true),
                    col(t!("Origen", "Source"), 100.0, false),
                ],
                varias: true,
                ..Tabla::default()
            },
        ];
        let p = Principal {
            paquetes: Vec::new(),
            resultados: Vec::new(),
            estados: [
                String::new(),
                t!(
                    "Escribe el nombre de un programa y pulsa Enter.",
                    "Type the name of a program and press Enter."
                ).into(),
            ],
            ayudante: false,
            version_nueva: None,
            falta_agente: configuracion::falta_agente(),
            revisar_despues: false,
        };
        p.lanzar(m, INSTALADOS, |t| t.cargar());
        tareas::buscar_version(m.envio.clone());
        Box::new(p)
    })
}

fn explicacion(a: Accion) -> Option<&'static str> {
    Some(match a {
        Accion::Historial => t!(
            "Lo que ha hecho WinGestor: actualizaciones, fallos, veredictos de la IA…",
            "What WinGestor has done: updates, failures, AI verdicts…"
        ),
        Accion::Revisar => {
            t!(
                "La IA revisa las actualizaciones (las seleccionadas o, si no hay ninguna, todas las que no tienen \
                 veredicto)",
                "The AI reviews the updates (the selected ones or, if none are selected, all those without a verdict)"
            )
        }
        Accion::Anterior => t!(
            "Volver a la versión que tenía antes de que WinGestor lo actualizara (30 días)",
            "Go back to the version it had before WinGestor updated it (30 days)"
        ),
        Accion::Ignorar => t!(
            "No proponer ni aplicar la versión disponible, o ninguna, de lo seleccionado",
            "Do not suggest or apply the available version, or any version, of the selected items"
        ),
        Accion::NoIgnorar => t!(
            "Volver a proponer las actualizaciones de lo seleccionado",
            "Suggest updates of the selected items again"
        ),
        Accion::GuardarLista => t!(
            "Guarda en un archivo qué programas de winget tienes, para instalarlos en otro equipo",
            "Save which winget programs you have to a file, to install them on another computer"
        ),
        Accion::AbrirLista => t!(
            "Abre una lista guardada (también las de «winget export») para instalar lo que falte",
            "Open a saved list (also those from “winget export”) to install what is missing"
        ),
        _ => return None,
    })
}

impl Principal {
    /// Empieza una tarea en su hilo; la pestaña queda ocupada hasta que acabe.
    fn lanzar(&self, m: &mut Marco, pestana: usize, f: impl FnOnce(&mut Tareas) + Send + 'static) {
        m.tablas[pestana].ocupada = true;
        tareas::lanzar(m.envio.clone(), pestana, self.paquetes.clone(), f);
    }

    fn filtrar(&mut self, m: &mut Marco) {
        let (columna, al_reves) = m.tablas[INSTALADOS].orden.unwrap_or_default();
        let visibles = modelo::visibles(
            &self.paquetes,
            &m.campos[INSTALADOS].campo.texto(),
            modelo::fuentes()[m.listas[0].elegida],
            m.casillas[0],
            columna,
            al_reves,
        );
        m.tablas[INSTALADOS].mostrar(visibles);
        if !m.tablas[INSTALADOS].ocupada {
            self.contar(m);
        }
    }

    fn contar(&mut self, m: &Marco) {
        let total = self.paquetes.len();
        let ver = m.tablas[INSTALADOS].visibles.len();
        let cuantos = |f: fn(&Paquete) -> bool| self.paquetes.iter().filter(|p| f(p)).count();
        let elementos = if ver == total {
            tf!("{total} elementos", "{total} items")
        } else {
            tf!("{ver} de {total} elementos", "{ver} of {total} items")
        };
        self.estados[INSTALADOS] = tf!(
            "{elementos}  ·  {} con actualización ({} aplicables)",
            "{elementos}  ·  {} with an update ({} can be applied)",
            cuantos(Paquete::hay_actualizacion),
            cuantos(Paquete::aplicable)
        );
        let ignoradas = cuantos(|p| p.ignorada.is_some());
        self.estados[INSTALADOS] += &match ignoradas {
            0 => String::new(),
            1 => t!("  ·  1 ignorada", "  ·  1 ignored").into(),
            n => tf!("  ·  {n} ignoradas", "  ·  {n} ignored"),
        };
    }

    fn ordenar_resultados(&self, m: &mut Marco) {
        let mut visibles: Vec<usize> = (0..self.resultados.len()).collect();
        if let Some((c, al_reves)) = m.tablas[BUSCAR].orden {
            visibles.sort_by_cached_key(|i| self.resultados[*i].celda(c).to_lowercase());
            if al_reves {
                visibles.reverse();
            }
        }
        m.tablas[BUSCAR].mostrar(visibles);
    }

    fn elegidos(&self, m: &Marco) -> Vec<&Paquete> {
        m.tablas[INSTALADOS]
            .elegidas
            .iter()
            .filter_map(|i| self.paquetes.get(*i))
            .collect()
    }

    fn unico(&self, m: &Marco) -> Option<&Paquete> {
        match self.elegidos(m)[..] {
            [p] => Some(p),
            _ => None,
        }
    }

    /// Lo seleccionado en la búsqueda o en la lista abierta que aún no está instalado.
    fn por_instalar(&self, m: &Marco) -> Vec<Encontrado> {
        m.tablas[BUSCAR]
            .elegidas
            .iter()
            .filter_map(|i| self.resultados.get(*i))
            .filter(|r| r.instalado.is_none())
            .cloned()
            .collect()
    }

    /// Si todo lo seleccionado ya se ignora, el botón sirve para lo contrario.
    fn ignorar(&self, m: &Marco) -> Accion {
        let elegidos = self.elegidos(m);
        if !elegidos.is_empty() && elegidos.iter().all(|p| p.ignorada.is_some()) {
            Accion::NoIgnorar
        } else {
            Accion::Ignorar
        }
    }

    /// Apunta qué versión hay instalada de cada resultado.
    fn casar(&self, resultados: &mut [Encontrado]) {
        for r in resultados {
            r.instalado = self
                .paquetes
                .iter()
                .find(|p| p.fuente == "Winget" && p.id.as_deref().is_some_and(|id| util::igual(id, &r.id)))
                .map(|p| p.version.clone().unwrap_or_else(|| t!("Sí", "Yes").into()));
        }
    }

    fn puede(&self, m: &Marco, a: Accion) -> bool {
        let libre = !m.tablas[INSTALADOS].ocupada;
        let buscando = m.tablas[BUSCAR].ocupada;
        match a {
            Accion::Recargar | Accion::ActualizarApp => libre,
            Accion::Revisar | Accion::ActualizarTodo => libre && self.paquetes.iter().any(Paquete::aplicable),
            Accion::ActualizarSeleccion => libre && self.elegidos(m).iter().any(|p| p.aplicable()),
            Accion::Anterior => {
                libre
                    && self
                        .unico(m)
                        .is_some_and(|p| p.fuente == "Winget" && p.anterior.is_some())
            }
            Accion::Desinstalar => libre && self.unico(m).is_some_and(|p| p.desinstalable),
            Accion::Ignorar | Accion::NoIgnorar => libre && self.elegidos(m).iter().any(|p| p.ignorable()),
            Accion::GuardarLista => libre && !buscando && self.paquetes.iter().any(|p| p.fuente == "Winget"),
            // Hace falta la lista completa para saber qué está ya instalado.
            Accion::AbrirLista => libre && !buscando,
            Accion::Buscar => !buscando && !m.campos[BUSCAR].campo.texto().trim().is_empty(),
            Accion::Instalar => !buscando && !self.por_instalar(m).is_empty(),
            _ => true,
        }
    }

    fn revisar(&mut self, m: &mut Marco) {
        let ia = Ia::leer();
        if ia.proveedor == SIN_IA {
            self.revisar_despues = true;
            self.ajustar_ia(m);
            return;
        }
        let elegidas: Vec<usize> = m.tablas[INSTALADOS].elegidas.iter().copied().collect();
        self.lanzar(m, INSTALADOS, move |t| t.revisar(&elegidas, ia.todas));
    }

    fn ajustar_ia(&mut self, m: &mut Marco) {
        if let Err(e) = ajustes_ia::abrir(Some(m)) {
            m.informar(t!(
                "Revisión con IA",
                "AI review"
            ), &tf!("No se pudo abrir la ventana: {}", "Could not open the window: {}", e.message()));
        }
    }

    fn buscar(&mut self, m: &mut Marco) {
        if !self.puede(m, Accion::Buscar) {
            return;
        }
        let texto = m.campos[BUSCAR].campo.texto().trim().to_owned();
        self.resultados.clear();
        m.tablas[BUSCAR].mostrar(Vec::new());
        self.lanzar(m, BUSCAR, move |t| t.buscar(&texto));
    }

    // ───────────────────────────── Dibujo ─────────────────────────────

    /// Un aviso encima de las pestañas, con sus botones a la derecha; devuelve dónde acaba.
    fn aviso(&self, m: &mut Marco, l: &Lienzo, y: f32, fondo: Color, texto: &str, botones: &[(Accion, Estilo)]) -> f32 {
        let t = m.tema;
        let an_botones: f32 = botones.iter().map(|(a, _)| m.ancho_boton(*a, a.nombre()) + 8.0).sum::<f32>() + 4.0;
        let an_texto = (m.an - 2.0 * MARGEN - 34.0 - an_botones).max(100.0);
        let al_texto = m.letras.medir(texto, Letra::Parrafo, an_texto).1;
        let al = al_texto.max(32.0) + 22.0;
        let c = Caja::new(MARGEN, y, m.an - 2.0 * MARGEN, al);
        l.relleno(c, 6.0, fondo);
        l.borde(c, 6.0, t.linea, 1.0);
        let y_texto = y + (al - al_texto) / 2.0;
        m.aviso(c, texto);
        m.parrafo(l, texto, c.x + 17.0, y_texto, an_texto, Letra::Parrafo, t.texto);
        let mut x = c.derecha() - 17.0 - an_botones + 12.0;
        for (a, estilo) in botones {
            let activa = self.puede(m, *a);
            x = m.boton(l, x, y + (al - 32.0) / 2.0, *a, *estilo, activa) + 8.0;
        }
        c.abajo() + 8.0
    }

    fn herramientas(&self, m: &mut Marco, l: &Lienzo, b: Caja) {
        use Accion::*;
        let botones = [
            (Recargar, 0.0, Estilo::Normal),
            (Historial, 8.0, Estilo::Normal),
            (Revisar, 8.0, Estilo::Normal),
            (Ajustes, 4.0, Estilo::Normal),
            (ActualizarSeleccion, 8.0, Estilo::Normal),
            (ActualizarTodo, 8.0, Estilo::Principal),
            (Anterior, 8.0, Estilo::Normal),
            (self.ignorar(m), 8.0, Estilo::Normal),
            (Desinstalar, 8.0, Estilo::Peligro),
        ];
        let interruptor = 48.0 + m.letras.ancho(solo(), Letra::Normal).ceil();
        let fijo = 200.0 + 8.0 + 162.0 + 12.0 + interruptor + 12.0;
        let ancho = |a: Accion| m.ancho_boton(a, a.nombre());

        // Si no caben todos, los menos usados se quedan solo con el icono.
        let mut solo_icono = vec![Ajustes];
        let mut total: f32 = botones
            .iter()
            .map(|(a, hueco, _)| hueco + if *a == Ajustes { 38.0 } else { ancho(*a) })
            .sum();
        for a in [
            Historial,
            Ignorar,
            NoIgnorar,
            Anterior,
            Desinstalar,
            Recargar,
            Revisar,
            ActualizarSeleccion,
            ActualizarTodo,
        ] {
            if fijo + total <= b.an {
                break;
            }
            if botones.iter().any(|(b, ..)| *b == a) {
                total -= ancho(a) - 38.0;
                solo_icono.push(a);
            }
        }

        let campo = Caja::new(b.x, b.y, (b.an - (fijo - 200.0) - total).max(120.0), b.al);
        m.cuadro(l, campo, INSTALADOS);
        let lista = Caja::new(campo.derecha() + 8.0, b.y, 162.0, b.al);
        m.lista(l, lista, 0);
        let mut x = m.interruptor(l, lista.derecha() + 12.0, b.y + 8.0, 0, solo()) + 12.0;
        for (a, hueco, estilo) in botones {
            let activa = self.puede(m, a);
            x = if solo_icono.contains(&a) {
                m.boton_icono(l, x + hueco, b.y, a, estilo, activa)
            } else {
                m.boton(l, x + hueco, b.y + 2.0, a, estilo, activa)
            };
        }
    }

    fn buscador(&self, m: &mut Marco, l: &Lienzo, b: Caja) {
        let ancho = |a: Accion| m.ancho_boton(a, a.nombre());
        let botones = [
            (Accion::Buscar, 8.0, Estilo::Normal),
            (Accion::Instalar, 8.0, Estilo::Principal),
            (Accion::AbrirLista, 24.0, Estilo::Normal),
            (Accion::GuardarLista, 8.0, Estilo::Normal),
        ];
        let an = b.an - botones.iter().map(|(a, hueco, _)| hueco + ancho(*a)).sum::<f32>();
        let campo = Caja::new(b.x, b.y, an, b.al);
        m.cuadro(l, campo, BUSCAR);
        let mut x = campo.derecha();
        for (a, hueco, estilo) in botones {
            let activa = self.puede(m, a);
            x = m.boton(l, x + hueco, b.y + 2.0, a, estilo, activa);
        }
    }
}

impl Vista for Principal {
    fn dibujar(&mut self, m: &mut Marco, l: &Lienzo) {
        let mut y = ALTO_TITULO;
        if let Some(v) = &self.version_nueva {
            let texto = tf!(
                "Hay una versión nueva de WinGestor: {v} (tienes la {}).",
                "A new version of WinGestor is available: {v} (you have {}).",
                util::VERSION
            );
            let fondo = m.tema.atencion;
            y = self.aviso(m, l, y, fondo, &texto, &[(Accion::ActualizarApp, Estilo::Principal)]);
        }
        if self.falta_agente {
            let botones = [
                (Accion::RestaurarAgente, Estilo::Principal),
                (Accion::QuitarAgente, Estilo::Normal),
            ];
            let fondo = m.tema.cuidado;
            y = self.aviso(m, l, y, fondo, falta_agente(), &botones);
        }
        m.pestanas(l, y, &[t!("Instalados", "Installed"), t!("Buscar e instalar", "Search and install")]);

        let barra = Caja::new(MARGEN, y + 49.0, m.an - 2.0 * MARGEN, 37.0);
        let tabla = Caja::new(MARGEN, y + 94.0, barra.an, (m.al - y - 94.0 - 39.0).max(40.0));
        let pestana = m.pestana;
        if pestana == INSTALADOS {
            self.herramientas(m, l, barra);
        } else {
            self.buscador(m, l, barra);
        }
        let este = &*self;
        m.dibujar_tabla(l, tabla, pestana, &|e, c| este.celda(pestana, e, c));

        let pie = Caja::new(24.0, m.al - 31.0, m.an - 48.0, 20.0);
        let texto = &self.estados[pestana];
        m.zona(pie, Zona::Estado, true, texto);
        m.texto(l, texto, pie, Letra::Normal, m.tema.texto3);
    }

    fn celda(&self, tabla: usize, elemento: usize, columna: usize) -> String {
        if tabla == INSTALADOS {
            self.paquetes.get(elemento).map(|p| p.celda(columna))
        } else {
            self.resultados.get(elemento).map(|r| r.celda(columna))
        }
        .unwrap_or_default()
    }

    fn activar(&mut self, m: &mut Marco, a: Accion) {
        // El teclado (F5) llega aquí sin pasar por un botón activo.
        if !self.puede(m, a) {
            return;
        }
        match a {
            Accion::Recargar => self.lanzar(m, INSTALADOS, |t| t.cargar()),
            Accion::Historial => {
                if let Err(e) = historial::abrir(Some(m.ventana)) {
                    m.informar(t!(
                        "Historial",
                        "History"
                    ), &tf!("No se pudo abrir la ventana: {}", "Could not open the window: {}", e.message()));
                }
            }
            Accion::Revisar => self.revisar(m),
            Accion::Ajustes => {
                self.revisar_despues = false;
                self.ajustar_ia(m);
            }
            Accion::ActualizarSeleccion => {
                let elegidas: Vec<usize> = m.tablas[INSTALADOS].elegidas.iter().copied().collect();
                self.lanzar(m, INSTALADOS, move |t| t.actualizar(Some(&elegidas)));
            }
            Accion::ActualizarTodo => self.lanzar(m, INSTALADOS, |t| t.actualizar(None)),
            Accion::Anterior => {
                if let Some(i) = self.unico(m).map(|p| p.indice) {
                    let ayudante = self.ayudante;
                    self.lanzar(m, INSTALADOS, move |t| t.anterior(i, ayudante));
                }
            }
            Accion::Desinstalar => {
                if let Some(i) = self.unico(m).map(|p| p.indice) {
                    self.lanzar(m, INSTALADOS, move |t| t.desinstalar(i));
                }
            }
            Accion::Buscar => self.buscar(m),
            Accion::Instalar => {
                let elegidos = self.por_instalar(m);
                self.lanzar(m, BUSCAR, move |t| match &elegidos[..] {
                    [uno] => t.instalar(uno),
                    varios => t.instalar_varios(varios),
                });
            }
            Accion::Ignorar | Accion::NoIgnorar => {
                let elegidos: Vec<usize> = m.tablas[INSTALADOS].elegidas.iter().copied().collect();
                self.lanzar(m, INSTALADOS, move |t| t.ignorar(&elegidos, a == Accion::Ignorar));
            }
            Accion::GuardarLista => self.lanzar(m, BUSCAR, |t| t.guardar_lista()),
            Accion::AbrirLista => self.lanzar(m, BUSCAR, |t| t.abrir_lista()),
            Accion::ActualizarApp => self.lanzar(m, INSTALADOS, |t| t.actualizar_app()),
            Accion::RestaurarAgente => {
                ajustes::fijar_arranque(true);
                registro::escribir(t!(
                    "Entrada de inicio del agente restaurada desde la ventana (había desaparecido)",
                    "Agent startup entry restored from the window (it had disappeared)"
                ));
                self.falta_agente = configuracion::falta_agente();
                self.estados[INSTALADOS] = match configuracion::arrancar_agente() {
                    Ok(()) if !self.falta_agente => t!(
                        "El agente vuelve a arrancar con Windows.",
                        "The agent starts with Windows again."
                    ).into(),
                    Ok(()) => t!(
                        "No se pudo restaurar el arranque del agente.",
                        "Could not restore the agent's startup entry."
                    ).into(),
                    Err(e) => tf!("No se pudo arrancar el agente: {e}", "Could not start the agent: {e}"),
                };
            }
            Accion::QuitarAgente => {
                ajustes::fijar_arranque(false);
                registro::escribir(
                    t!(
                        "Configuración: el agente ya no arranca con Windows (elegido en el aviso de la ventana)",
                        "Settings: the agent no longer starts with Windows (chosen in the window's notice)"
                    ),
                );
                self.falta_agente = false;
            }
            _ => {}
        }
    }

    fn cambiado(&mut self, m: &mut Marco, z: Zona) {
        match z {
            Zona::Campo(INSTALADOS) | Zona::Lista(_) | Zona::Casilla(_) => self.filtrar(m),
            Zona::Cabecera(_) if m.pestana == INSTALADOS => self.filtrar(m),
            Zona::Cabecera(_) => self.ordenar_resultados(m),
            _ => {}
        }
    }

    fn entrar(&mut self, m: &mut Marco, campo: usize) {
        if campo == BUSCAR {
            self.buscar(m);
        }
    }

    fn recado(&mut self, m: &mut Marco, r: Recado) {
        match r {
            Recado::Estado(p, texto) => self.estados[p] = texto,
            Recado::Contar(detras) => {
                self.contar(m);
                self.estados[INSTALADOS] += &detras;
            }
            Recado::Sumar(detras) => self.estados[INSTALADOS] += &detras,
            Recado::Paquetes(lista) => {
                self.paquetes = lista;
                m.tablas[INSTALADOS].elegidas.clear();
                self.filtrar(m);
                // Mientras no haya cargado winget no se sabe qué está instalado: se queda como estaba.
                if self.paquetes.iter().any(|p| p.fuente == "Winget") {
                    let mut resultados = std::mem::take(&mut self.resultados);
                    self.casar(&mut resultados);
                    self.resultados = resultados;
                }
            }
            Recado::Ayudante(si) => self.ayudante = si,
            Recado::Veredictos(lista) => {
                for Veredicto {
                    indice,
                    veredicto,
                    motivo,
                } in lista
                {
                    if let Some(p) = self.paquetes.get_mut(indice) {
                        p.veredicto = veredicto;
                        p.motivo_ia = motivo;
                    }
                }
                self.filtrar(m);
            }
            Recado::Resultados(mut lista) => {
                self.casar(&mut lista);
                self.resultados = lista;
                m.tablas[BUSCAR].elegidas.clear();
                self.ordenar_resultados(m);
            }
            Recado::Lista(mut lista) => {
                self.casar(&mut lista);
                self.resultados = lista;
                m.tablas[BUSCAR].elegidas.clear();
                self.ordenar_resultados(m);
                m.tablas[BUSCAR].elegidas = (0..self.resultados.len())
                    .filter(|i| self.resultados[*i].instalado.is_none())
                    .collect();
                self.estados[BUSCAR] += &match m.tablas[BUSCAR].elegidas.len() {
                    0 => t!("  ·  ya los tienes todos", "  ·  you already have them all").into(),
                    n => tf!("  ·  sin instalar: {n}, ya seleccionados", "  ·  not installed: {n}, already selected"),
                };
            }
            Recado::Ignoradas(lista) => {
                for (indice, ignorada) in lista {
                    if let Some(p) = self.paquetes.get_mut(indice) {
                        p.ignorada = ignorada;
                    }
                }
                self.filtrar(m);
                self.contar(m);
            }
            Recado::Instalado(id) => {
                if let Some(r) = self.resultados.iter_mut().find(|r| r.id == id) {
                    r.instalado = Some(r.version.clone().unwrap_or_else(|| t!("Sí", "Yes").into()));
                }
                self.activar(m, Accion::Recargar);
            }
            Recado::VersionNueva(v) => self.version_nueva = Some(v),
            Recado::Libre(p) => m.tablas[p].ocupada = false,
            Recado::Cerrar => m.cerrar(),
            Recado::AjustesIa if std::mem::take(&mut self.revisar_despues) && Ia::leer().proveedor != SIN_IA => {
                self.activar(m, Accion::Revisar);
            }
            _ => {}
        }
    }

    fn explicar(&self, m: &Marco, z: Zona) -> Option<String> {
        match z {
            Zona::Boton(a) => {
                let corto = m.caja_de(z)?.an <= 38.0;
                match (corto, explicacion(a)) {
                    (true, Some(e)) => Some(format!("{}\n{e}", a.nombre())),
                    (true, None) => Some(a.nombre().into()),
                    (false, e) => e.map(Into::into),
                }
            }
            Zona::Estado => Some(self.estados[m.pestana].clone()),
            Zona::Fila(n) => {
                let columna = m.columna_del_raton()?;
                let elemento = *m.tablas[m.pestana].visibles.get(n)?;
                if m.pestana == INSTALADOS && columna.0 == COLUMNA_ESTADO {
                    return self.paquetes.get(elemento)?.explicacion();
                }
                // Lo que no cabe en su columna, entero.
                let texto = self.celda(m.pestana, elemento, columna.0);
                (m.letras.ancho(&texto, Letra::Normal) > columna.1 - 16.0).then_some(texto)
            }
            _ => None,
        }
    }
}
