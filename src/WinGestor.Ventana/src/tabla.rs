//! Lo que se ve de una tabla: columnas, orden, selección y desplazamiento (sin dibujo: se puede probar). Los elementos se
//! nombran por su posición en la lista original (la misma con la que se le piden cosas al motor).

use std::collections::BTreeSet;

use crate::lienzo::Caja;

pub const ALTO_FILA: f32 = 36.0;
const ANCHO_MINIMO: f32 = 40.0;
/// Lo que se guarda para la columna que ocupa el resto; si no cabe, las demás se estrechan.
const RESTO_MINIMO: f32 = 180.0;

pub struct Columna {
    pub titulo: &'static str,
    /// Ancho fijo, o None para el resto del espacio.
    pub ancho: Option<f32>,
    /// En el color de énfasis.
    pub destacada: bool,
}

pub const fn col(titulo: &'static str, ancho: f32, destacada: bool) -> Columna {
    Columna {
        titulo,
        ancho: Some(ancho),
        destacada,
    }
}

pub const fn resto(titulo: &'static str) -> Columna {
    Columna {
        titulo,
        ancho: None,
        destacada: false,
    }
}

#[derive(Default)]
pub struct Tabla {
    pub nombre: &'static str,
    pub columnas: Vec<Columna>,
    pub visibles: Vec<usize>,
    pub elegidas: BTreeSet<usize>,
    /// Se pueden seleccionar varias filas.
    pub varias: bool,
    /// Columna por la que se ordena (None: como han llegado) y si es al revés.
    pub orden: Option<(usize, bool)>,
    /// El orden de siempre, que no se señala con la flecha.
    pub orden_inicial: Option<(usize, bool)>,
    /// Dónde acaba cada fila visible, si no son todas iguales.
    pub fines: Option<Vec<f32>>,
    pub desplazada: f32,
    /// Posiciones en `visibles`: la última pulsada y donde empezó la selección con Mayús.
    pub cursor: usize,
    pub ancla: usize,
    pub filas: Caja,
    pub ocupada: bool,
}

impl Tabla {
    /// Dónde empieza una fila (o dónde acaban todas, con `n` = cuántas hay).
    pub fn arriba(&self, n: usize) -> f32 {
        match &self.fines {
            Some(_) if n == 0 => 0.0,
            Some(f) => f.get(n - 1).or(f.last()).copied().unwrap_or(0.0),
            None => n as f32 * ALTO_FILA,
        }
    }

    pub fn total(&self) -> f32 {
        self.arriba(self.visibles.len())
    }

    /// La primera fila que se ve.
    pub fn primera(&self) -> usize {
        match &self.fines {
            Some(f) => f.partition_point(|fin| *fin <= self.desplazada),
            None => (self.desplazada / ALTO_FILA) as usize,
        }
    }

    pub fn maximo(&self) -> f32 {
        (self.total() - self.filas.al).max(0.0)
    }

    pub fn desplazar(&mut self, a: f32) {
        self.desplazada = a.clamp(0.0, self.maximo());
    }

    pub fn elegir(&mut self, posicion: usize, sumar: bool, hasta: bool) {
        let Some(&elemento) = self.visibles.get(posicion) else {
            return;
        };
        self.cursor = posicion;
        if hasta && self.varias {
            let ancla = self.ancla.min(self.visibles.len() - 1);
            let (a, b) = (ancla.min(posicion), ancla.max(posicion));
            self.elegidas = self.visibles[a..=b].iter().copied().collect();
            return;
        }
        self.ancla = posicion;
        if sumar {
            let estaba = self.elegidas.remove(&elemento);
            if !self.varias {
                self.elegidas.clear();
            }
            if !estaba {
                self.elegidas.insert(elemento);
            }
        } else {
            self.elegidas = BTreeSet::from([elemento]);
        }
    }

    pub fn todas(&mut self) {
        if self.varias {
            self.elegidas = self.visibles.iter().copied().collect();
        }
    }

    /// Mueve el cursor con el teclado y lo deja a la vista.
    pub fn mover(&mut self, filas: isize, hasta: bool) {
        if self.visibles.is_empty() {
            return;
        }
        let ultimo = self.visibles.len() - 1;
        let nuevo = if self.elegidas.is_empty() && filas.abs() == 1 {
            self.cursor.min(ultimo)
        } else {
            self.cursor.saturating_add_signed(filas).min(ultimo)
        };
        self.elegir(nuevo, false, hasta);
        let (y, fin) = (self.arriba(nuevo), self.arriba(nuevo + 1));
        self.desplazar(
            self.desplazada
                .clamp((fin - self.filas.al).max(0.0).min(y), y),
        );
    }

    /// Alto y posición del tirador de la barra de desplazamiento.
    pub fn tirador(&self) -> Option<(f32, f32)> {
        let max = self.maximo();
        (max > 0.0).then(|| {
            let al = (self.filas.al * self.filas.al / self.total()).max(28.0);
            (
                al,
                self.filas.y + (self.filas.al - al) * self.desplazada / max,
            )
        })
    }

    /// Quita de la selección lo que el filtro esconde y vuelve a encajar el desplazamiento.
    pub fn mostrar(&mut self, visibles: Vec<usize>) {
        self.visibles = visibles;
        let quedan: BTreeSet<usize> = self.visibles.iter().copied().collect();
        self.elegidas.retain(|i| quedan.contains(i));
        self.desplazar(self.desplazada);
    }

    /// Posición y ancho de cada columna en una tabla de ancho `an` que empieza en `x`.
    pub fn repartir(&self, mut x: f32, an: f32) -> Vec<(f32, f32)> {
        let fijas: f32 = self.columnas.iter().filter_map(|c| c.ancho).sum();
        let queda = (an - fijas).max(RESTO_MINIMO.min(an / 2.0));
        let encoge = ((an - queda) / fijas).min(1.0);
        self.columnas
            .iter()
            .map(|c| {
                let an = c.ancho.map_or(queda, |a| a * encoge);
                x += an;
                (x - an, an)
            })
            .collect()
    }

    /// Mueve el borde derecho de una columna. La que ocupa el resto se ajusta con la siguiente, al revés.
    pub fn ensanchar(&mut self, columna: usize, cuanto: f32) {
        let (i, cuanto) = if self.columnas[columna].ancho.is_some() {
            (columna, cuanto)
        } else {
            (columna + 1, -cuanto)
        };
        if let Some(a) = self.columnas.get_mut(i).and_then(|c| c.ancho.as_mut()) {
            *a = (*a + cuanto).clamp(ANCHO_MINIMO, 900.0);
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn tabla(n: usize) -> Tabla {
        Tabla {
            visibles: (0..n).collect(),
            varias: true,
            filas: Caja::new(0.0, 0.0, 500.0, 100.0),
            columnas: vec![resto("A"), col("B", 100.0, false), col("C", 50.0, false)],
            ..Default::default()
        }
    }

    #[test]
    fn seleccion() {
        let mut t = tabla(10);
        t.elegir(2, false, false);
        t.elegir(5, false, true);
        assert_eq!(t.elegidas, BTreeSet::from([2, 3, 4, 5]));
        t.elegir(3, true, false);
        assert_eq!(t.elegidas, BTreeSet::from([2, 4, 5]));
        t.mostrar(vec![4, 9]);
        assert_eq!(t.elegidas, BTreeSet::from([4]));
        // La selección empezó en una fila que ya no existe.
        t.elegir(0, false, true);
        assert_eq!(t.elegidas, BTreeSet::from([4, 9]));
    }

    #[test]
    fn teclado_y_desplazamiento() {
        let mut t = tabla(10);
        t.mover(1, false);
        assert_eq!(t.cursor, 0, "la primera flecha elige la primera fila");
        t.mover(100, false);
        assert_eq!((t.cursor, t.desplazada), (9, 260.0));
        t.fines = Some(vec![50.0, 150.0, 170.0]);
        t.mostrar(vec![0, 1, 2]);
        assert_eq!((t.total(), t.desplazada, t.primera()), (170.0, 70.0, 1));
        tabla(0).mover(1, true);
    }

    #[test]
    fn columnas_ajustables() {
        let mut t = tabla(1);
        assert_eq!(t.repartir(10.0, 500.0), [(10.0, 350.0), (360.0, 100.0), (460.0, 50.0)]);
        t.ensanchar(0, 30.0);
        assert_eq!(t.repartir(0.0, 500.0)[0].1, 380.0);
        // Si no caben, se estrechan todas y la tabla sigue acabando donde debe.
        let r = tabla(1).repartir(0.0, 300.0);
        assert_eq!(r[0].1, 150.0);
        let r = tabla(1).repartir(0.0, 240.0);
        assert_eq!(r, [(0.0, 120.0), (120.0, 80.0), (200.0, 40.0)]);
        t.ensanchar(2, -500.0);
        assert_eq!(t.columnas[2].ancho, Some(ANCHO_MINIMO));
    }
}
