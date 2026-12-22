//! Accesibilidad (UI Automation): lo que necesitan un lector de pantalla o cualquier programa de ayuda para saber qué
//! hay en la ventana y pulsarlo. Trabaja sobre las mismas partes que el ratón ([`Marco::partes`]).
//!
//! Windows llama a estos objetos en el hilo de la ventana (`UseComThreading`), así que pueden usar [`marco::con`].

#![allow(non_upper_case_globals)] // Los nombres de las constantes son los de Windows.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{BOOL, BSTR, Error, HRESULT, IUnknown, IUnknownImpl, PCWSTR, Result, implement};

use crate::marco::{self, Abierta, Marco, WM_FOCO, Zona};

fn no_esta() -> Error {
    Error::from_hresult(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32))
}

/// «No hay»: S_OK con un puntero nulo.
fn nada() -> Error {
    Error::empty()
}

/// Una parte de la ventana o, sin zona, la ventana entera.
#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IRawElementProviderFragmentRoot,
    IInvokeProvider,
    IToggleProvider,
    IValueProvider,
    ISelectionItemProvider,
    IExpandCollapseProvider,
    Agile = false
)]
struct Elemento {
    /// Un número y no un HWND: así el objeto se puede soltar desde cualquier hilo.
    ventana: isize,
    zona: Option<Zona>,
}

/// Lo que no tiene sentido para quien no ve la ventana (el hueco de detrás, las barras) no se cuenta.
fn se_cuenta(z: Zona) -> bool {
    !matches!(z, Zona::Fuera | Zona::Barra | Zona::Borde(_))
}

fn madre(z: Zona) -> Option<Zona> {
    matches!(z, Zona::Fila(_)).then_some(Zona::Tabla)
}

/// Las partes que cuelgan de otra (o de la ventana).
fn hijas(a: &Abierta, de: Option<Zona>) -> Vec<Zona> {
    a.marco
        .partes
        .iter()
        .map(|p| p.zona)
        .filter(|z| se_cuenta(*z) && madre(*z) == de)
        .collect()
}

/// Dos números que identifican una zona mientras la ventana está abierta.
fn numero(z: Zona) -> (i32, i32) {
    match z {
        Zona::Minimizar => (1, 0),
        Zona::Maximizar => (2, 0),
        Zona::Cerrar => (3, 0),
        Zona::Pestana(i) => (4, i as i32),
        Zona::Campo(i) => (5, i as i32),
        Zona::Lista(i) => (6, i as i32),
        Zona::Opcion(i) => (7, i as i32),
        Zona::Fuera => (8, 0),
        Zona::Casilla(i) => (9, i as i32),
        Zona::Boton(a) => (10, a as i32),
        Zona::Cabecera(i) => (11, i as i32),
        Zona::Borde(i) => (12, i as i32),
        Zona::Tabla => (13, 0),
        Zona::Fila(i) => (14, i as i32),
        Zona::Barra => (15, 0),
        Zona::Estado => (16, 0),
        Zona::Aviso(i) => (17, i as i32),
        Zona::Dialogo(i) => (18, i as i32),
    }
}

fn tipo(z: Option<Zona>) -> UIA_CONTROLTYPE_ID {
    match z {
        None => UIA_WindowControlTypeId,
        Some(z) => match z {
            Zona::Pestana(_) => UIA_TabItemControlTypeId,
            Zona::Campo(_) => UIA_EditControlTypeId,
            Zona::Lista(_) => UIA_ComboBoxControlTypeId,
            Zona::Opcion(_) => UIA_ListItemControlTypeId,
            Zona::Casilla(_) => UIA_CheckBoxControlTypeId,
            Zona::Cabecera(_) => UIA_HeaderItemControlTypeId,
            Zona::Tabla => UIA_ListControlTypeId,
            Zona::Fila(_) => UIA_ListItemControlTypeId,
            Zona::Estado | Zona::Aviso(_) => UIA_TextControlTypeId,
            _ => UIA_ButtonControlTypeId,
        },
    }
}

/// Una fila se lee entera: «Nombre: Foo, Versión: 1.2…», sin las columnas vacías.
fn leer_fila(a: &Abierta, posicion: usize) -> Option<String> {
    let t = a.marco.tablas.get(a.marco.tabla)?;
    let elemento = *t.visibles.get(posicion)?;
    let partes: Vec<String> = t
        .columnas
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let texto = a.vista.celda(a.marco.tabla, elemento, i);
            match (texto.is_empty(), i == 0 || c.titulo.is_empty()) {
                (true, _) => None,
                (_, true) => Some(texto),
                _ => Some(format!("{}: {texto}", c.titulo)),
            }
        })
        .collect();
    Some(partes.join(", "))
}

/// Dónde está el foco: en una tabla, en la fila del cursor.
fn enfocada(m: &Marco) -> Zona {
    match m.foco {
        Zona::Tabla => m
            .tablas
            .get(m.tabla)
            .map(|t| Zona::Fila(t.cursor))
            .filter(|z| m.caja_de(*z).is_some())
            .unwrap_or(Zona::Tabla),
        z => z,
    }
}

impl Elemento {
    fn new(ventana: HWND, zona: Option<Zona>) -> Self {
        Self {
            ventana: ventana.0 as isize,
            zona,
        }
    }
}

impl Elemento_Impl {
    fn hwnd(&self) -> HWND {
        HWND(self.ventana as _)
    }

    fn con<R>(&self, f: impl FnOnce(&mut Abierta) -> R) -> Result<R> {
        marco::con(self.hwnd(), f).ok_or_else(no_esta)
    }

    fn otro(&self, zona: Option<Zona>) -> IRawElementProviderFragment {
        Elemento {
            ventana: self.ventana,
            zona,
        }
        .into()
    }

    /// Lo mismo que pulsarlo con el ratón. Se manda a la cola: puede abrir otra ventana o una pregunta.
    fn pulsar(&self) -> Result<()> {
        let zona = self.zona.ok_or_else(nada)?;
        self.con(|a| a.marco.pulsar_luego(zona))
    }
}

impl IRawElementProviderSimple_Impl for Elemento_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider | ProviderOptions_UseComThreading)
    }

    fn GetPatternProvider(&self, patron: UIA_PATTERN_ID) -> Result<IUnknown> {
        let Some(z) = self.zona else { return Err(nada()) };
        let vale = match z {
            Zona::Campo(_) => patron == UIA_ValuePatternId,
            Zona::Lista(_) => patron == UIA_ExpandCollapsePatternId || patron == UIA_ValuePatternId,
            Zona::Casilla(_) => patron == UIA_TogglePatternId,
            Zona::Pestana(_) | Zona::Opcion(_) | Zona::Fila(_) => patron == UIA_SelectionItemPatternId,
            Zona::Tabla | Zona::Estado | Zona::Aviso(_) => false,
            _ => patron == UIA_InvokePatternId,
        };
        if vale { Ok(self.to_interface()) } else { Err(nada()) }
    }

    fn GetPropertyValue(&self, propiedad: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let z = self.zona;
        self.con(|a| {
            let parte = z.and_then(|z| a.marco.partes.iter().find(|p| p.zona == z));
            match propiedad {
                UIA_ControlTypePropertyId => tipo(z).0.into(),
                UIA_NamePropertyId => {
                    let nombre = match z {
                        None => Some(a.marco.titulo.clone()),
                        Some(Zona::Fila(n)) => leer_fila(a, n),
                        _ => parte.map(|p| p.nombre.clone()),
                    };
                    BSTR::from(nombre.unwrap_or_default()).into()
                }
                UIA_AutomationIdPropertyId => match z {
                    Some(z) => BSTR::from(format!("{z:?}")).into(),
                    None => VARIANT::default(),
                },
                UIA_IsEnabledPropertyId => parte.is_none_or(|p| p.activa).into(),
                UIA_IsKeyboardFocusablePropertyId => z
                    .is_some_and(|z| z.con_tabulador() || matches!(z, Zona::Fila(_)))
                    .into(),
                UIA_HasKeyboardFocusPropertyId => (z == Some(enfocada(&a.marco))).into(),
                UIA_IsPasswordPropertyId => {
                    matches!(z, Some(Zona::Campo(i)) if a.marco.campos[i].secreto).into()
                }
                // Los cambios de estado se leen cuando el lector acaba lo que esté diciendo.
                UIA_LiveSettingPropertyId if z == Some(Zona::Estado) => Polite.0.into(),
                UIA_IsControlElementPropertyId | UIA_IsContentElementPropertyId => true.into(),
                _ => VARIANT::default(),
            }
        })
    }

    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        if self.zona.is_some() {
            return Err(nada());
        }
        // SAFETY: ventana propia.
        unsafe { UiaHostProviderFromHwnd(self.hwnd()) }
    }
}

impl IRawElementProviderFragment_Impl for Elemento_Impl {
    fn Navigate(&self, hacia: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let z = self.zona;
        let destino = self.con(|a| match hacia {
            NavigateDirection_Parent => z.map(madre),
            NavigateDirection_FirstChild => hijas(a, z).first().map(|h| Some(*h)),
            NavigateDirection_LastChild => hijas(a, z).last().map(|h| Some(*h)),
            _ => {
                let z = z?;
                let hermanas = hijas(a, madre(z));
                let i = hermanas.iter().position(|h| *h == z)?;
                let i = if hacia == NavigateDirection_NextSibling {
                    i + 1
                } else {
                    i.checked_sub(1)?
                };
                hermanas.get(i).map(|h| Some(*h))
            }
        })?;
        destino.map(|d| self.otro(d)).ok_or_else(nada)
    }

    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        // El de la ventana lo pone Windows.
        let Some(z) = self.zona else { return Err(nada()) };
        let (clase, i) = numero(z);
        // SAFETY: vector propio de tres enteros; pasa a ser de quien llama.
        unsafe {
            let v = SafeArrayCreateVector(VT_I4, 0, 3);
            if v.is_null() {
                return Err(no_esta());
            }
            for (n, valor) in [UiaAppendRuntimeId as i32, clase, i].iter().enumerate() {
                if let Err(e) = SafeArrayPutElement(v, &(n as i32), (&raw const *valor).cast()) {
                    let _ = SafeArrayDestroy(v);
                    return Err(e);
                }
            }
            Ok(v)
        }
    }

    fn BoundingRectangle(&self) -> Result<UiaRect> {
        let Some(z) = self.zona else {
            return Ok(UiaRect::default()); // El de la ventana lo sabe Windows.
        };
        self.con(|a| {
            let caja = a.marco.vista_de(z)?;
            let (left, top, width, height) = a.marco.en_pantalla(caja);
            Some(UiaRect {
                left,
                top,
                width,
                height,
            })
        })?
        .ok_or_else(no_esta)
    }

    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Err(nada())
    }

    fn SetFocus(&self) -> Result<()> {
        let ventana = self.hwnd();
        // SAFETY: ventana propia; fuera de `con`, porque manda mensajes a la misma ventana.
        let _ = unsafe { SetFocus(Some(ventana)) };
        let Some(z) = self.zona else { return Ok(()) };
        self.con(|a| {
            let m = &mut a.marco;
            if let Zona::Fila(n) = z {
                let t = &mut m.tablas[m.tabla];
                t.cursor = n.min(t.visibles.len().saturating_sub(1));
                m.enfocar(Zona::Tabla);
            } else if z.con_tabulador() {
                m.enfocar(z);
            }
            m.repintar();
        })
    }

    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(Elemento {
            ventana: self.ventana,
            zona: None,
        }
        .into())
    }
}

impl IRawElementProviderFragmentRoot_Impl for Elemento_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        let z = self.con(|a| {
            let (x, y) = a.marco.desde_pantalla(x, y);
            a.marco.en(x, y).map(|(z, _)| z).filter(|z| se_cuenta(*z))
        })?;
        Ok(self.otro(z))
    }

    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        let z = self.con(|a| enfocada(&a.marco))?;
        Ok(self.otro(Some(z)))
    }
}

impl IInvokeProvider_Impl for Elemento_Impl {
    fn Invoke(&self) -> Result<()> {
        self.pulsar()
    }
}

impl IToggleProvider_Impl for Elemento_Impl {
    fn Toggle(&self) -> Result<()> {
        self.pulsar()
    }

    fn ToggleState(&self) -> Result<ToggleState> {
        self.con(|a| match self.zona {
            Some(Zona::Casilla(i)) if a.marco.casillas[i] => ToggleState_On,
            _ => ToggleState_Off,
        })
    }
}

impl IValueProvider_Impl for Elemento_Impl {
    fn SetValue(&self, valor: &PCWSTR) -> Result<()> {
        // SAFETY: cadena terminada en cero de quien llama.
        let texto = unsafe { valor.to_string() }.unwrap_or_default();
        self.con(|a| {
            if let Some(Zona::Campo(i)) = self.zona {
                a.poner_texto(i, &texto);
            }
        })
    }

    fn Value(&self) -> Result<BSTR> {
        self.con(|a| {
            let m = &a.marco;
            BSTR::from(match self.zona {
                Some(Zona::Campo(i)) if !m.campos[i].secreto => m.campos[i].campo.texto(),
                Some(Zona::Lista(i)) => m.listas[i].opciones[m.listas[i].elegida].to_owned(),
                _ => String::new(),
            })
        })
    }

    fn IsReadOnly(&self) -> Result<BOOL> {
        Ok((!matches!(self.zona, Some(Zona::Campo(_)))).into())
    }
}

impl ISelectionItemProvider_Impl for Elemento_Impl {
    fn Select(&self) -> Result<()> {
        match self.zona {
            Some(Zona::Fila(n)) => self.con(|a| a.elegir_fila(n, false)),
            _ => self.pulsar(),
        }
    }

    fn AddToSelection(&self) -> Result<()> {
        match self.zona {
            Some(Zona::Fila(n)) if !self.IsSelected()?.as_bool() => self.con(|a| a.elegir_fila(n, true)),
            Some(Zona::Fila(_)) => Ok(()),
            _ => self.pulsar(),
        }
    }

    fn RemoveFromSelection(&self) -> Result<()> {
        match self.zona {
            Some(Zona::Fila(n)) if self.IsSelected()?.as_bool() => self.con(|a| a.elegir_fila(n, true)),
            _ => Ok(()),
        }
    }

    fn IsSelected(&self) -> Result<BOOL> {
        self.con(|a| {
            let m = &a.marco;
            match self.zona {
                Some(Zona::Pestana(i)) => m.pestana == i,
                Some(Zona::Opcion(n)) => m.opcion_elegida() == Some(n),
                Some(Zona::Fila(n)) => {
                    let t = &m.tablas[m.tabla];
                    t.visibles.get(n).is_some_and(|e| t.elegidas.contains(e))
                }
                _ => false,
            }
            .into()
        })
    }

    fn SelectionContainer(&self) -> Result<IRawElementProviderSimple> {
        Ok(Elemento {
            ventana: self.ventana,
            zona: self.zona.and_then(madre),
        }
        .into())
    }
}

impl IExpandCollapseProvider_Impl for Elemento_Impl {
    fn Expand(&self) -> Result<()> {
        if self.ExpandCollapseState()? == ExpandCollapseState_Collapsed {
            self.pulsar()?;
        }
        Ok(())
    }

    fn Collapse(&self) -> Result<()> {
        if self.ExpandCollapseState()? == ExpandCollapseState_Expanded {
            self.pulsar()?;
        }
        Ok(())
    }

    fn ExpandCollapseState(&self) -> Result<ExpandCollapseState> {
        self.con(|a| {
            if a.marco.opcion_elegida().is_some() {
                ExpandCollapseState_Expanded
            } else {
                ExpandCollapseState_Collapsed
            }
        })
    }
}

/// Contesta a WM_GETOBJECT si quien pregunta usa UI Automation.
pub fn responder(ventana: HWND, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    if l.0 as i32 != UiaRootObjectId {
        return None;
    }
    let raiz: IRawElementProviderSimple = Elemento::new(ventana, None).into();
    // SAFETY: parámetros del mensaje y objeto propio.
    Some(unsafe { UiaReturnRawElementProvider(ventana, w, l, &raiz) })
}

fn escuchan() -> bool {
    // SAFETY: consulta sin parámetros.
    unsafe { UiaClientsAreListening() }.as_bool()
}

/// Ha cambiado el foco. Se avisa después (WM_FOCO): quien escucha pregunta enseguida, y ahora la ventana está ocupada.
pub fn foco(m: &Marco) {
    if escuchan() {
        // SAFETY: ventana propia.
        let _ = unsafe { PostMessageW(Some(m.ventana), WM_FOCO, WPARAM(0), LPARAM(0)) };
    }
}

fn avisar(ventana: HWND, zona: Zona, evento: UIA_EVENT_ID) {
    let elemento: IRawElementProviderSimple = Elemento::new(ventana, Some(zona)).into();
    // SAFETY: objeto propio.
    let _ = unsafe { UiaRaiseAutomationEvent(&elemento, evento) };
}

/// Respuesta a WM_FOCO.
pub fn avisar_foco(ventana: HWND) {
    if let Some(z) = marco::con(ventana, |a| enfocada(&a.marco)) {
        avisar(ventana, z, UIA_AutomationFocusChangedEventId);
    }
}

/// Ha cambiado el texto de estado.
pub fn avisar_estado(ventana: HWND) {
    if escuchan() {
        avisar(ventana, Zona::Estado, UIA_LiveRegionChangedEventId);
    }
}

pub fn desconectar(ventana: HWND) {
    // SAFETY: así avisa Windows a UI Automation de que la ventana desaparece.
    unsafe { UiaReturnRawElementProvider(ventana, WPARAM(0), LPARAM(0), None) };
}
