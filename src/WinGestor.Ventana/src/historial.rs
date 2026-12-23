//! El historial: lo que ha hecho WinGestor (`agente.log`), lo más reciente arriba, con filtros.

use windows::Win32::Foundation::HWND;
use windows::core::Result;

use crate::lienzo::{Caja, Letra, Lienzo};
use crate::marco::{self, ALTO_TITULO, Accion, Cuadro, Estilo, Forma, Lista, Marco, Vista, Zona};
use crate::tabla::{ALTO_FILA, Tabla, col, resto};
use crate::util;

const COLUMNA_TEXTO: usize = 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Clase {
    Otra,
    Actualizado,
    Fallo,
    Ia,
    Reinicio,
}

impl Clase {
    fn icono(self) -> &'static str {
        match self {
            Self::Actualizado => "✅",
            Self::Fallo => "❌",
            Self::Ia => "🤖",
            Self::Reinicio => "🔁",
            Self::Otra => "·",
        }
    }

    /// Los apuntes pueden estar en los dos idiomas, según el que hubiera al escribirlos.
    fn de(texto: &str) -> Self {
        let empieza = |con: &[&str]| con.iter().any(|c| texto.starts_with(c));
        if empieza(&["Actualizado", "Vuelta atrás", "Updated", "Rolled back"]) {
            Self::Actualizado
        } else if empieza(&["Fallo", "Failed", "Error"])
            || ["no se pudo", "could not"].iter().any(|c| texto.to_lowercase().contains(c))
        {
            Self::Fallo
        } else if empieza(&["IA", "La IA", "AI", "The AI"]) {
            Self::Ia
        } else if empieza(&[
            "Reiniciar",
            "Pospuesto",
            "En espera",
            "Fin de la espera",
            "Gestor de reinicio",
            "Restart",
            "Postponed",
            "Waiting",
            "Done waiting",
        ]) || texto.contains("usan sus archivos")
            || texto.contains("using its files")
        {
            Self::Reinicio
        } else {
            Self::Otra
        }
    }
}

struct Apunte {
    /// Ver `fecha_corta`.
    fecha: String,
    clase: Clase,
    texto: String,
}

/// "20/12 10:05" o "Dec 20 10:05".
fn fecha_corta(f: &str) -> String {
    const MESES: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (mes, dia, hora) = (&f[5..7], &f[8..10], &f[11..16]);
    match mes.parse::<usize>().ok().and_then(|m| MESES.get(m.wrapping_sub(1))) {
        Some(nombre) if crate::idioma::ingles() => format!("{nombre} {dia} {hora}"),
        _ => format!("{dia}/{mes} {hora}"),
    }
}

/// "yyyy-MM-dd HH:mm:ss  texto"; las líneas que siguen sin fecha son del mismo apunte. El último, el primero.
fn leer(registro: &str) -> Vec<Apunte> {
    let mut apuntes: Vec<Apunte> = Vec::new();
    for linea in registro.lines() {
        let fecha = linea.get(..19).filter(|f| {
            linea.len() > 21
                && f.bytes().zip(b"0000-00-00 00:00:00").all(|(b, m)| match m {
                    b'0' => b.is_ascii_digit(),
                    m => b == *m,
                })
        });
        if let Some(f) = fecha {
            let texto = linea[19..].trim().to_owned();
            apuntes.push(Apunte {
                fecha: fecha_corta(f),
                clase: Clase::de(&texto),
                texto,
            });
        } else if let Some(a) = apuntes.last_mut()
            && !linea.trim().is_empty()
        {
            a.texto.push('\n');
            a.texto += linea.trim();
        }
    }
    apuntes.reverse();
    apuntes
}

struct Historial {
    apuntes: Vec<Apunte>,
    /// Alto de cada apunte con el ancho de columna de la última vez.
    altos: Vec<f32>,
    ancho: f32,
}

pub fn abrir(duena: Option<HWND>) -> Result<HWND> {
    let forma = Forma {
        titulo: t!("Historial de WinGestor", "WinGestor history").into(),
        tamano: (1000.0, 640.0),
        minimo: (560.0, 320.0),
        fija: false,
        duena,
        bloquea: false,
    };
    marco::abrir(forma, |m| {
        m.listas = vec![Lista {
            nombre: t!("Qué se ve", "Show"),
            opciones: vec![
                t!("Todo", "All"),
                t!("✅ Actualizaciones", "✅ Updates"),
                t!("❌ Fallos", "❌ Failures"),
                t!("🤖 IA", "🤖 AI"),
                t!("🔁 Reinicios y esperas", "🔁 Restarts and waits"),
            ],
            elegida: 0,
        }];
        m.campos = vec![Cuadro {
            nombre: t!("Buscar", "Search"),
            indicacion: t!("Buscar (programa, motivo…)", "Search (program, reason…)").into(),
            ..Cuadro::default()
        }];
        m.tablas = vec![Tabla {
            nombre: t!("Historial", "History"),
            columnas: vec![col(t!(
                "Fecha",
                "Date"
            ), 100.0, false), col("", 40.0, false), resto(t!("Qué pasó", "What happened"))],
            ..Tabla::default()
        }];
        let texto = std::fs::read(archivo()).unwrap_or_default();
        let h = Historial {
            apuntes: leer(&String::from_utf8_lossy(&texto)),
            altos: Vec::new(),
            ancho: 0.0,
        };
        h.filtrar(m);
        Box::new(h)
    })
}

fn archivo() -> std::path::PathBuf {
    util::carpeta_datos().join("agente.log")
}

impl Historial {
    fn filtrar(&self, m: &mut Marco) {
        let clase = match m.listas[0].elegida {
            1 => Some(Clase::Actualizado),
            2 => Some(Clase::Fallo),
            3 => Some(Clase::Ia),
            4 => Some(Clase::Reinicio),
            _ => None,
        };
        let busca = m.campos[0].campo.texto().trim().to_lowercase();
        let mut visibles: Vec<usize> = (0..self.apuntes.len())
            .filter(|i| {
                let a = &self.apuntes[*i];
                clase.is_none_or(|c| a.clase == c) && a.texto.to_lowercase().contains(&busca)
            })
            .collect();
        match m.tablas[0].orden {
            // Ya van de la más reciente a la más antigua.
            Some((0, false)) => visibles.reverse(),
            Some((0, true)) | None => {}
            Some((c, al_reves)) => {
                visibles.sort_by_cached_key(|i| self.celda(0, *i, c).to_lowercase());
                if al_reves {
                    visibles.reverse();
                }
            }
        }
        m.tablas[0].mostrar(visibles);
        self.colocar(m);
    }

    /// Dónde acaba cada fila, con los altos ya medidos.
    fn colocar(&self, m: &mut Marco) {
        let mut y = 0.0;
        let fines = m.tablas[0]
            .visibles
            .iter()
            .map(|i| {
                y += self.altos.get(*i).copied().unwrap_or(ALTO_FILA);
                y
            })
            .collect();
        m.tablas[0].fines = Some(fines);
    }

    /// Mide otra vez las filas si ha cambiado el ancho de la columna del texto.
    fn medir(&mut self, m: &mut Marco) {
        let ancho = m.columnas(0)[COLUMNA_TEXTO].1 - 16.0;
        if (ancho - self.ancho).abs() < 0.5 || ancho < 20.0 {
            return;
        }
        self.ancho = ancho;
        self.altos = self
            .apuntes
            .iter()
            .map(|a| {
                let al = m.letras.medir(&a.texto, Letra::Parrafo, ancho).1;
                // Las de una línea, como en las demás tablas.
                if al < 20.0 { ALTO_FILA } else { (al + 16.0).ceil() }
            })
            .collect();
        self.colocar(m);
    }
}

impl Vista for Historial {
    fn dibujar(&mut self, m: &mut Marco, l: &Lienzo) {
        let y = ALTO_TITULO + 4.0;
        let an = m.an - 32.0;
        m.lista(l, Caja::new(16.0, y, 220.0, 36.0), 0);
        let an_boton = m.ancho_boton(Accion::AbrirArchivo, Accion::AbrirArchivo.nombre());
        m.cuadro(l, Caja::new(244.0, y, an - 220.0 - 16.0 - an_boton, 36.0), 0);
        m.boton(l, 16.0 + an - an_boton, y + 2.0, Accion::AbrirArchivo, Estilo::Normal, true);

        let c = Caja::new(16.0, y + 44.0, an, m.al - y - 44.0 - 36.0);
        m.tablas[0].filas = Caja::new(c.x, c.y + 40.0, c.an, c.al - 40.0);
        self.medir(m);
        let este = &*self;
        m.dibujar_tabla(l, c, 0, &|e, columna| este.celda(0, e, columna));

        let texto = tf!(
            "{} de {} apuntes · {}", "{} of {} entries · {}",
            m.tablas[0].visibles.len(),
            self.apuntes.len(),
            archivo().display()
        );
        let pie = Caja::new(16.0, m.al - 28.0, an, 18.0);
        m.zona(pie, Zona::Estado, true, &texto);
        m.texto(l, &texto, pie, Letra::Normal, m.tema.texto2);
    }

    fn celda(&self, _tabla: usize, elemento: usize, columna: usize) -> String {
        let a = &self.apuntes[elemento];
        match columna {
            0 => a.fecha.clone(),
            1 => a.clase.icono().into(),
            _ => a.texto.clone(),
        }
    }

    fn activar(&mut self, _m: &mut Marco, a: Accion) {
        if a == Accion::AbrirArchivo && archivo().is_file() {
            marco::abrir_con_windows(archivo());
        }
    }

    fn cambiado(&mut self, m: &mut Marco, z: Zona) {
        if matches!(z, Zona::Lista(_) | Zona::Campo(_) | Zona::Cabecera(_)) {
            self.filtrar(m);
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn lee_y_clasifica_el_registro() {
        let a = leer(
            "2026-12-20 10:00:00  Actualizado: X 1 → 2\r\n  detalle\n\n2026-12-20 10:05:09  IA: Y segura\n\
             2026-12-21 08:00:00  Z: no se pudo instalar\n2026-12-21 08:00:01  En espera: juego\nsin fecha",
        );
        let clases: Vec<Clase> = a.iter().map(|a| a.clase).collect();
        assert_eq!(clases, [Clase::Reinicio, Clase::Fallo, Clase::Ia, Clase::Actualizado]);
        assert_eq!(a[3].texto, "Actualizado: X 1 → 2\ndetalle");
        assert_eq!(a[0].texto, "En espera: juego\nsin fecha");
        assert_eq!(a[2].fecha, "20/12 10:05");
        crate::idioma::en_ingles(|| assert_eq!(fecha_corta("2026-12-20 10:05:09"), "Dec 20 10:05"));
        let clase = |t: &str| Clase::de(t);
        assert_eq!(clase("Updated winget VLC 1 → 2"), Clase::Actualizado);
        assert_eq!(clase("Updating WinGestor 1 → 2"), Clase::Otra);
        assert_eq!(clase("VLC: Could not install"), Clase::Fallo);
        assert_eq!(clase("AI: today's limit of 60 reviews has been reached"), Clase::Ia);
        assert_eq!(clase("Restart Manager: closed (VLC)"), Clase::Reinicio);
        assert_eq!(clase("Waiting: you are presenting"), Clase::Reinicio);
        assert!(leer("basura\nñññññññññññññññññññññññññ").is_empty());
    }
}
