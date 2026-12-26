//! Lo que mandan los hilos que trabajan a la ventana que los ha lanzado: textos de estado, listas y preguntas.

use std::sync::mpsc::{Sender, channel};

use serde_json::Value;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::modelo::{Encontrado, Paquete};

/// Mensaje que recibe la ventana cuando tiene recados.
pub const WM_RECADO: u32 = WM_APP + 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Respuesta {
    Principal,
    Secundaria,
    Cerrar,
}

/// Una pregunta con hasta tres botones.
#[derive(Clone, Debug, Default)]
pub struct Pregunta {
    pub titulo: String,
    pub texto: String,
    pub principal: Option<String>,
    pub secundaria: Option<String>,
    pub cerrar: String,
}

impl Pregunta {
    pub fn aviso(titulo: &str, texto: &str) -> Self {
        Self {
            titulo: titulo.into(),
            texto: texto.into(),
            cerrar: t!("Cerrar", "Close").into(),
            ..Self::default()
        }
    }
}

pub struct Veredicto {
    pub indice: usize,
    pub veredicto: Option<String>,
    pub motivo: Option<String>,
}

/// Cómo está un requisito del primer inicio.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Situacion {
    #[default]
    Comprobando,
    Bien,
    Falta,
    FaltaOpcional,
    Instalando,
    Fallo,
}

pub enum Recado {
    Preguntar(Pregunta, Sender<Respuesta>),
    /// Texto de estado de una pestaña.
    Estado(usize, String),
    /// Se cuentan otra vez los elementos y se añade esto detrás.
    Contar(String),
    /// Se añade al texto de estado que haya.
    Sumar(String),
    Paquetes(Vec<Paquete>),
    Ayudante(bool),
    Veredictos(Vec<Veredicto>),
    Resultados(Vec<Encontrado>),
    /// Los programas de una lista guardada: se eligen los que faltan.
    Lista(Vec<Encontrado>),
    /// Lo que se ignora de cada paquete, por su índice.
    Ignoradas(Vec<(usize, Option<String>)>),
    /// Se ha instalado el programa con este identificador.
    Instalado(String),
    VersionNueva(String),
    /// Ha terminado lo que se hacía en una pestaña.
    Libre(usize),
    Cerrar,
    /// Se han guardado los ajustes de la IA (se manda a la ventana desde la que se abrieron).
    AjustesIa,
    /// Cómo va un requisito del primer inicio.
    Requisito {
        indice: usize,
        nombre: String,
        situacion: Situacion,
        detalle: String,
    },
    /// Se han comprobado todos.
    Requisitos(Result<Value, String>),
}

/// Para mandar recados a una ventana desde cualquier hilo.
#[derive(Clone)]
pub struct Envio {
    canal: Sender<Recado>,
    ventana: isize,
}

impl Envio {
    pub fn new(canal: Sender<Recado>, ventana: HWND) -> Self {
        Self {
            canal,
            ventana: ventana.0 as isize,
        }
    }

    pub fn mandar(&self, r: Recado) {
        // Si la ventana ya se ha cerrado no hay a quién avisar.
        if self.canal.send(r).is_ok() {
            // SAFETY: si la ventana ya no existe, PostMessage falla sin más.
            let _ = unsafe { PostMessageW(Some(HWND(self.ventana as _)), WM_RECADO, WPARAM(0), LPARAM(0)) };
        }
    }

    pub fn ventana(&self) -> HWND {
        HWND(self.ventana as _)
    }

    /// Pregunta en la ventana y espera. Si se cierra sin contestar, es como pulsar «Cerrar».
    pub fn preguntar(&self, p: Pregunta) -> Respuesta {
        let (envio, respuesta) = channel();
        self.mandar(Recado::Preguntar(p, envio));
        respuesta.recv().unwrap_or(Respuesta::Cerrar)
    }
}
