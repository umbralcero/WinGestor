//! Lo que se escribe en un cuadro de texto de una línea: texto, cursor y selección (sin dibujo: se puede probar).

#[derive(Default)]
pub struct Campo {
    letras: Vec<char>,
    pub cursor: usize,
    ancla: usize,
}

impl Campo {
    pub fn texto(&self) -> String {
        self.letras.iter().collect()
    }

    pub fn vacio(&self) -> bool {
        self.letras.is_empty()
    }

    /// Principio y fin de lo seleccionado (iguales si no hay nada).
    pub fn seleccion(&self) -> (usize, usize) {
        (self.cursor.min(self.ancla), self.cursor.max(self.ancla))
    }

    pub fn seleccionado(&self) -> String {
        let (a, b) = self.seleccion();
        self.letras[a..b].iter().collect()
    }

    /// Posición en unidades UTF-16, que es como cuenta DirectWrite.
    pub fn utf16(&self, posicion: usize) -> u32 {
        self.letras[..posicion]
            .iter()
            .map(|c| c.len_utf16() as u32)
            .sum()
    }

    pub fn desde_utf16(&self, posicion: u32) -> usize {
        let mut suma = 0;
        self.letras
            .iter()
            .position(|c| {
                suma += c.len_utf16() as u32;
                suma > posicion
            })
            .unwrap_or(self.letras.len())
    }

    pub fn mover(&mut self, a: usize, seleccionando: bool) {
        self.cursor = a.min(self.letras.len());
        if !seleccionando {
            self.ancla = self.cursor;
        }
    }

    pub fn todo(&mut self) {
        self.ancla = 0;
        self.cursor = self.letras.len();
    }

    /// Sustituye lo seleccionado. Los saltos de línea de lo pegado pasan a espacios.
    pub fn insertar(&mut self, texto: &str) {
        let (a, b) = self.seleccion();
        let nuevas: Vec<char> = texto
            .replace("\r\n", " ")
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let fin = a + nuevas.len();
        self.letras.splice(a..b, nuevas);
        self.mover(fin, false);
    }

    fn palabra(&self, atras: bool) -> usize {
        let mut i = self.cursor;
        if atras {
            while i > 0 && self.letras[i - 1].is_whitespace() {
                i -= 1;
            }
            while i > 0 && !self.letras[i - 1].is_whitespace() {
                i -= 1;
            }
        } else {
            while i < self.letras.len() && !self.letras[i].is_whitespace() {
                i += 1;
            }
            while i < self.letras.len() && self.letras[i].is_whitespace() {
                i += 1;
            }
        }
        i
    }

    pub fn paso(&mut self, atras: bool, palabra: bool, seleccionando: bool) {
        let (a, b) = self.seleccion();
        let destino = if palabra {
            self.palabra(atras)
        } else if a != b && !seleccionando {
            if atras { a } else { b }
        } else if atras {
            self.cursor.saturating_sub(1)
        } else {
            self.cursor + 1
        };
        self.mover(destino, seleccionando);
    }

    pub fn fin(&mut self, seleccionando: bool) {
        self.mover(self.letras.len(), seleccionando);
    }

    pub fn borrar(&mut self, atras: bool, palabra: bool) {
        let (a, b) = self.seleccion();
        if a == b {
            self.paso(atras, palabra, true);
        }
        self.insertar("");
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn escribir_y_borrar() {
        let mut c = Campo::default();
        c.insertar("hola mundo");
        c.borrar(true, false);
        assert_eq!(c.texto(), "hola mund");
        c.borrar(true, true);
        assert_eq!(c.texto(), "hola ");
        c.todo();
        assert_eq!(c.seleccionado(), "hola ");
        c.insertar("año\r\n2026");
        assert_eq!(c.texto(), "año 2026");
        c.mover(0, false);
        c.borrar(true, false);
        c.borrar(false, false);
        assert_eq!(c.texto(), "ño 2026");
    }

    #[test]
    fn cursor_con_emojis() {
        let mut c = Campo::default();
        c.insertar("a🤖b");
        assert_eq!(c.utf16(2), 3);
        assert_eq!(c.desde_utf16(3), 2);
        assert_eq!(c.desde_utf16(99), 3);
        c.paso(true, false, true);
        assert_eq!(c.seleccion(), (2, 3));
        c.paso(true, false, false);
        assert_eq!((c.cursor, c.seleccion()), (2, (2, 2)));
    }
}
