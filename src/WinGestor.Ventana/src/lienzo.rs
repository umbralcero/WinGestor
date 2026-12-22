//! Dibujo: Direct2D y DirectWrite sobre una superficie transparente (DirectComposition), para que se vea el fondo Mica
//! que pone Windows. Todas las medidas son independientes de la escala de la pantalla (1 = un píxel al 100 %).

use std::cell::RefCell;
use std::collections::HashMap;

use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::WindowsAndMessaging::HICON;
use windows::core::{Interface, PCWSTR, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::tema::{Color, TRANSPARENTE};

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Caja {
    pub x: f32,
    pub y: f32,
    pub an: f32,
    pub al: f32,
}

impl Caja {
    pub const fn new(x: f32, y: f32, an: f32, al: f32) -> Self {
        Self { x, y, an, al }
    }

    pub fn contiene(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.an && y >= self.y && y < self.y + self.al
    }

    pub fn derecha(&self) -> f32 {
        self.x + self.an
    }

    pub fn abajo(&self) -> f32 {
        self.y + self.al
    }

    /// Más pequeña (o más grande, en negativo) por cada lado.
    pub fn dentro(&self, h: f32, v: f32) -> Self {
        Self::new(
            self.x + h,
            self.y + v,
            (self.an - 2.0 * h).max(0.0),
            (self.al - 2.0 * v).max(0.0),
        )
    }

    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.derecha(),
            bottom: self.abajo(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Letra {
    Normal,
    Semi,
    Negrita,
    Titulo,
    Grande,
    Icono,
    IconoPequeno,
    /// Con saltos de línea, para diálogos y explicaciones.
    Parrafo,
    ParrafoSemi,
    /// Notas en letra pequeña, con saltos de línea.
    Nota,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Lado {
    Izquierda,
    Centro,
}

const ICONOS: &[u8] = include_bytes!("../recursos/iconos.ttf");

/// DirectWrite y las fuentes: no depende de la tarjeta gráfica.
pub struct Letras {
    fabrica: IDWriteFactory5,
    formatos: HashMap<Letra, IDWriteTextFormat>,
    anchos: RefCell<HashMap<(Letra, String), f32>>,
}

impl Letras {
    pub fn new() -> Result<Self> {
        // SAFETY: llamadas COM con punteros válidos; ICONOS es estático, así que vive más que el cargador.
        unsafe {
            let fabrica: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let cargador = fabrica.CreateInMemoryFontFileLoader()?;
            fabrica.RegisterFontFileLoader(&cargador)?;
            let archivo = cargador.CreateInMemoryFontFileReference(
                &fabrica,
                ICONOS.as_ptr().cast(),
                ICONOS.len() as u32,
                None,
            )?;
            let conjunto = fabrica.CreateFontSetBuilder()?;
            conjunto.AddFontFile(&archivo)?;
            let coleccion: IDWriteFontCollection = fabrica
                .CreateFontCollectionFromFontSet(&conjunto.CreateFontSet()?)?
                .cast()?;

            let mut formatos = HashMap::new();
            for (letra, peso, tamano) in [
                (Letra::Normal, DWRITE_FONT_WEIGHT_NORMAL, 14.0),
                (Letra::Semi, DWRITE_FONT_WEIGHT_SEMI_BOLD, 14.0),
                (Letra::Negrita, DWRITE_FONT_WEIGHT_BOLD, 14.0),
                (Letra::Titulo, DWRITE_FONT_WEIGHT_NORMAL, 12.0),
                (Letra::Grande, DWRITE_FONT_WEIGHT_SEMI_BOLD, 20.0),
                (Letra::Icono, DWRITE_FONT_WEIGHT_NORMAL, 14.0),
                (Letra::IconoPequeno, DWRITE_FONT_WEIGHT_NORMAL, 12.0),
                (Letra::Parrafo, DWRITE_FONT_WEIGHT_NORMAL, 14.0),
                (Letra::ParrafoSemi, DWRITE_FONT_WEIGHT_SEMI_BOLD, 14.0),
                (Letra::Nota, DWRITE_FONT_WEIGHT_NORMAL, 12.0),
            ] {
                let icono = matches!(letra, Letra::Icono | Letra::IconoPequeno);
                let f = fabrica.CreateTextFormat(
                    if icono {
                        w!("FluentSystemIcons-Regular")
                    } else {
                        w!("Segoe UI")
                    },
                    icono.then_some(&coleccion),
                    peso,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    tamano,
                    w!("es-ES"),
                )?;
                if !matches!(letra, Letra::Parrafo | Letra::ParrafoSemi | Letra::Nota) {
                    f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                    f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                }
                formatos.insert(letra, f);
            }
            Ok(Self {
                fabrica,
                formatos,
                anchos: RefCell::default(),
            })
        }
    }

    pub fn disponer(
        &self,
        texto: &str,
        letra: Letra,
        an: f32,
        al: f32,
    ) -> Result<IDWriteTextLayout> {
        let t: Vec<u16> = texto.encode_utf16().collect();
        // SAFETY: DirectWrite copia el texto.
        unsafe {
            self.fabrica
                .CreateTextLayout(&t, &self.formatos[&letra], an, al)
        }
    }

    /// Ancho y alto de un texto en un hueco de ancho `an`.
    pub fn medir(&self, texto: &str, letra: Letra, an: f32) -> (f32, f32) {
        let mut m = DWRITE_TEXT_METRICS::default();
        if let Ok(d) = self.disponer(texto, letra, an, 10_000.0) {
            // SAFETY: estructura propia.
            let _ = unsafe { d.GetMetrics(&mut m) };
        }
        (m.widthIncludingTrailingWhitespace, m.height)
    }

    /// Ancho de un texto fijo de la interfaz (se recuerda).
    pub fn ancho(&self, texto: &str, letra: Letra) -> f32 {
        *self
            .anchos
            .borrow_mut()
            .entry((letra, texto.to_owned()))
            .or_insert_with(|| self.medir(texto, letra, 10_000.0).0)
    }
}

pub struct Lienzo {
    dc: ID2D1DeviceContext,
    fabrica: ID2D1Factory,
    cadena: IDXGISwapChain1,
    pincel: ID2D1SolidColorBrush,
    logo: Option<ID2D1Bitmap>,
    // Se quedan vivos mientras exista la ventana.
    _composicion: (
        IDCompositionDevice,
        IDCompositionTarget,
        IDCompositionVisual,
    ),
}

impl Lienzo {
    pub fn new(ventana: HWND, an: u32, al: u32, ppp: f32, icono: HICON) -> Result<Self> {
        // SAFETY: llamadas COM con punteros válidos; la ventana es de este hilo.
        unsafe {
            let crear = |tipo: D3D_DRIVER_TYPE| -> Result<ID3D11Device> {
                let mut d = None;
                D3D11CreateDevice(
                    None,
                    tipo,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_SINGLETHREADED,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut d),
                    None,
                    None,
                )?;
                Ok(d.expect("D3D11CreateDevice no ha fallado"))
            };
            // Para dibujar textos y rectángulos sobra con la CPU (WARP), y no carga el controlador de la tarjeta
            // gráfica, que ocupa bastante más memoria que toda la ventana.
            let d3d = crear(D3D_DRIVER_TYPE_WARP).or_else(|_| crear(D3D_DRIVER_TYPE_HARDWARE))?;
            let dxgi: IDXGIDevice = d3d.cast()?;
            let fabrica_dxgi: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let cadena = fabrica_dxgi.CreateSwapChainForComposition(
                &dxgi,
                &DXGI_SWAP_CHAIN_DESC1 {
                    Width: an.max(1),
                    Height: al.max(1),
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 2,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                    AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                    ..Default::default()
                },
                None,
            )?;

            let fabrica: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dc = fabrica
                .CreateDevice(&dxgi)?
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let pincel = dc.CreateSolidColorBrush(&TRANSPARENTE, None)?;

            let composicion: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let destino = composicion.CreateTargetForHwnd(ventana, true)?;
            let visual = composicion.CreateVisual()?;
            visual.SetContent(&cadena)?;
            destino.SetRoot(&visual)?;
            composicion.Commit()?;

            let logo = (|| -> Result<ID2D1Bitmap> {
                let wic: IWICImagingFactory =
                    CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
                let origen = wic.CreateBitmapFromHICON(icono)?;
                let convertido = wic.CreateFormatConverter()?;
                convertido.Initialize(
                    &origen,
                    &windows::Win32::Graphics::Imaging::GUID_WICPixelFormat32bppPBGRA,
                    windows::Win32::Graphics::Imaging::WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    windows::Win32::Graphics::Imaging::WICBitmapPaletteTypeCustom,
                )?;
                dc.CreateBitmapFromWicBitmap(&convertido, None)?.cast()
            })()
            .ok();

            let lienzo = Self {
                dc,
                fabrica: fabrica.cast()?,
                cadena,
                pincel,
                logo,
                _composicion: (composicion, destino, visual),
            };
            lienzo.destino(ppp)?;
            Ok(lienzo)
        }
    }

    fn destino(&self, ppp: f32) -> Result<()> {
        // SAFETY: la superficie es la de la cadena propia.
        unsafe {
            let superficie: IDXGISurface = self.cadena.GetBuffer(0)?;
            let propiedades = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: ppp,
                dpiY: ppp,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let mapa = self
                .dc
                .CreateBitmapFromDxgiSurface(&superficie, Some(&propiedades))?;
            self.dc.SetTarget(&mapa);
            self.dc.SetDpi(ppp, ppp);
        }
        Ok(())
    }

    pub fn redimensionar(&self, an: u32, al: u32, ppp: f32) -> Result<()> {
        // SAFETY: se suelta la superficie antes de cambiar el tamaño, como pide DXGI.
        unsafe {
            self.dc.SetTarget(None);
            self.cadena.ResizeBuffers(
                0,
                an.max(1),
                al.max(1),
                DXGI_FORMAT_UNKNOWN,
                DXGI_SWAP_CHAIN_FLAG(0),
            )?;
        }
        self.destino(ppp)
    }

    pub fn empezar(&self, fondo: Color) {
        // SAFETY: BeginDraw/EndDraw van emparejados (empezar/terminar).
        unsafe {
            self.dc.BeginDraw();
            self.dc.Clear(Some(&fondo));
        }
    }

    pub fn terminar(&self) -> Result<()> {
        // SAFETY: ver `empezar`.
        unsafe {
            self.dc.EndDraw(None, None)?;
            self.cadena.Present(1, DXGI_PRESENT(0)).ok()
        }
    }

    fn con(&self, c: Color) -> &ID2D1SolidColorBrush {
        // SAFETY: pincel propio.
        unsafe { self.pincel.SetColor(&c) };
        &self.pincel
    }

    pub fn relleno(&self, c: Caja, radio: f32, color: Color) {
        let r = D2D1_ROUNDED_RECT {
            rect: c.d2d(),
            radiusX: radio,
            radiusY: radio,
        };
        // SAFETY: dentro de BeginDraw; estructuras propias.
        unsafe { self.dc.FillRoundedRectangle(&r, self.con(color)) };
    }

    /// Borde de un píxel, por dentro de la caja.
    pub fn borde(&self, c: Caja, radio: f32, color: Color, grosor: f32) {
        let r = D2D1_ROUNDED_RECT {
            rect: c.dentro(grosor / 2.0, grosor / 2.0).d2d(),
            radiusX: radio - grosor / 2.0,
            radiusY: radio - grosor / 2.0,
        };
        // SAFETY: como en `relleno`.
        unsafe {
            self.dc
                .DrawRoundedRectangle(&r, self.con(color), grosor, None)
        };
    }

    pub fn linea(&self, a: (f32, f32), b: (f32, f32), color: Color, grosor: f32) {
        // SAFETY: como en `relleno`.
        unsafe {
            self.dc.DrawLine(
                Vector2 { x: a.0, y: a.1 },
                Vector2 { x: b.0, y: b.1 },
                self.con(color),
                grosor,
                None,
            );
        }
    }

    pub fn circulo(&self, x: f32, y: f32, radio: f32, color: Color) {
        let e = D2D1_ELLIPSE {
            point: Vector2 { x, y },
            radiusX: radio,
            radiusY: radio,
        };
        // SAFETY: como en `relleno`.
        unsafe { self.dc.FillEllipse(&e, self.con(color)) };
    }

    /// Arco de circunferencia (ángulos en vueltas): el anillo de «trabajando».
    pub fn arco(
        &self,
        (x, y): (f32, f32),
        radio: f32,
        desde: f32,
        vueltas: f32,
        color: Color,
        grosor: f32,
    ) {
        let punto = |v: f32| {
            let a = v * std::f32::consts::TAU;
            Vector2 {
                x: x + radio * a.sin(),
                y: y - radio * a.cos(),
            }
        };
        // SAFETY: geometría propia, cerrada antes de dibujarla.
        let _ = unsafe {
            (|| -> Result<()> {
                let g = self.fabrica.CreatePathGeometry()?;
                let s = g.Open()?;
                s.BeginFigure(punto(desde), D2D1_FIGURE_BEGIN_HOLLOW);
                s.AddArc(&D2D1_ARC_SEGMENT {
                    point: punto(desde + vueltas),
                    size: D2D_SIZE_F {
                        width: radio,
                        height: radio,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: if vueltas > 0.5 {
                        D2D1_ARC_SIZE_LARGE
                    } else {
                        D2D1_ARC_SIZE_SMALL
                    },
                });
                s.EndFigure(D2D1_FIGURE_END_OPEN);
                s.Close()?;
                let trazo = self.fabrica.CreateStrokeStyle(
                    &D2D1_STROKE_STYLE_PROPERTIES {
                        startCap: D2D1_CAP_STYLE_ROUND,
                        endCap: D2D1_CAP_STYLE_ROUND,
                        ..Default::default()
                    },
                    None,
                )?;
                self.dc.DrawGeometry(&g, self.con(color), grosor, &trazo);
                Ok(())
            })()
        };
    }

    pub fn texto(&self, letras: &Letras, t: &str, c: Caja, letra: Letra, color: Color, lado: Lado) {
        if t.is_empty() || c.an <= 0.0 {
            return;
        }
        let t: Vec<u16> = t.encode_utf16().collect();
        let f = &letras.formatos[&letra];
        // SAFETY: como en `relleno`; el texto vive durante la llamada.
        unsafe {
            let _ = f.SetTextAlignment(if lado == Lado::Centro {
                DWRITE_TEXT_ALIGNMENT_CENTER
            } else {
                DWRITE_TEXT_ALIGNMENT_LEADING
            });
            // Sin color en los emojis.
            self.dc.DrawText(
                &t,
                f,
                &c.d2d(),
                self.con(color),
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        }
    }

    pub fn dispuesto(&self, d: &IDWriteTextLayout, x: f32, y: f32, color: Color) {
        // SAFETY: como en `relleno`.
        unsafe {
            self.dc.DrawTextLayout(
                Vector2 { x, y },
                d,
                self.con(color),
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
    }

    pub fn logo(&self, c: Caja) {
        if let Some(l) = &self.logo {
            // SAFETY: como en `relleno`.
            unsafe {
                self.dc.DrawBitmap(
                    l,
                    Some(&c.d2d()),
                    1.0,
                    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    None,
                    None,
                );
            }
        }
    }

    /// Dibuja solo dentro de una caja.
    pub fn recortado(&self, c: Caja, dibujar: impl FnOnce()) {
        // SAFETY: Push y Pop van emparejados.
        unsafe {
            self.dc
                .PushAxisAlignedClip(&c.d2d(), D2D1_ANTIALIAS_MODE_ALIASED);
            dibujar();
            self.dc.PopAxisAlignedClip();
        }
    }

    /// Dibuja girado 180° alrededor de un punto (la flecha del orden ascendente).
    pub fn girado(&self, x: f32, y: f32, dibujar: impl FnOnce()) {
        // SAFETY: se restaura la transformación al salir.
        unsafe {
            self.dc.SetTransform(&Matrix3x2 {
                m11: -1.0,
                m12: 0.0,
                m21: 0.0,
                m22: -1.0,
                m31: 2.0 * x,
                m32: 2.0 * y,
            });
            dibujar();
            self.dc.SetTransform(&Matrix3x2::identity());
        }
    }
}

/// Cadena de Windows a partir de un `Vec<u16>` terminado en cero.
pub fn pcwstr(t: &[u16]) -> PCWSTR {
    PCWSTR(t.as_ptr())
}
