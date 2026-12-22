//! Colores de Windows 11, en claro y oscuro, con el color de énfasis del usuario.

use windows::UI::ViewManagement::{UIColorType, UISettings};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

pub type Color = D2D1_COLOR_F;

const fn canal(argb: u32, bit: u32) -> f32 {
    ((argb >> bit) & 0xFF) as f32 / 255.0
}

const fn color(argb: u32) -> Color {
    Color {
        a: canal(argb, 24),
        r: canal(argb, 16),
        g: canal(argb, 8),
        b: canal(argb, 0),
    }
}

#[derive(Clone, Copy)]
pub struct Tema {
    pub oscuro: bool,
    /// Fondo si no hay Mica (transparencia desactivada).
    pub fondo: Color,
    /// Desplegables, avisos y diálogos.
    pub flotante: Color,
    pub texto: Color,
    pub texto2: Color,
    pub texto3: Color,
    pub texto_no: Color,
    pub control: Color,
    pub control_encima: Color,
    pub control_pulsado: Color,
    pub control_no: Color,
    pub borde: Color,
    pub borde_abajo: Color,
    pub borde_campo: Color,
    pub borde_fuerte: Color,
    pub sutil: Color,
    pub sutil_pulsado: Color,
    pub linea: Color,
    pub pestana: Color,
    pub barra: Color,
    pub enfasis: Color,
    pub enfasis_texto: Color,
    pub sobre_enfasis: Color,
    pub peligro: Color,
    pub sombra: Color,
    /// Fondo de los avisos: hay algo nuevo, o algo va mal.
    pub atencion: Color,
    pub cuidado: Color,
}

impl Tema {
    /// Cómo lo tiene ahora Windows.
    pub fn actual() -> Self {
        let forzado = std::env::args().any(|a| a == "--oscuro");
        let ajustes = UISettings::new().ok();
        let de = |t: UIColorType, sin: u32| {
            ajustes
                .as_ref()
                .and_then(|a| a.GetColorValue(t).ok())
                .map_or(color(sin), |c| {
                    color(u32::from_be_bytes([255, c.R, c.G, c.B]))
                })
        };
        let oscuro = forzado || de(UIColorType::Background, 0xFFFF_FFFF).r < 0.5;
        let acento = de(UIColorType::Accent, 0xFF00_78D4);
        if oscuro {
            Self {
                oscuro,
                fondo: color(0xFF20_2020),
                flotante: color(0xFF2C_2C2C),
                texto: color(0xFFFF_FFFF),
                texto2: color(0xC5FF_FFFF),
                texto3: color(0x87FF_FFFF),
                texto_no: color(0x5DFF_FFFF),
                control: color(0x0FFF_FFFF),
                control_encima: color(0x15FF_FFFF),
                control_pulsado: color(0x08FF_FFFF),
                control_no: color(0x0BFF_FFFF),
                borde: color(0x12FF_FFFF),
                borde_abajo: color(0x12FF_FFFF),
                borde_campo: color(0x8BFF_FFFF),
                borde_fuerte: color(0x8BFF_FFFF),
                sutil: color(0x0FFF_FFFF),
                sutil_pulsado: color(0x0AFF_FFFF),
                linea: color(0x15FF_FFFF),
                pestana: color(0x0FFF_FFFF),
                barra: color(0x8BFF_FFFF),
                enfasis: de(UIColorType::AccentLight2, 0xFF60_CDFF),
                enfasis_texto: de(UIColorType::AccentLight3, 0xFF99_EBFF),
                sobre_enfasis: color(0xFF00_0000),
                peligro: color(0xFFC4_2B1C),
                sombra: color(0x4D00_0000),
                atencion: color(0x08FF_FFFF),
                cuidado: color(0xFF43_3519),
            }
        } else {
            Self {
                oscuro,
                fondo: color(0xFFF3_F3F3),
                flotante: color(0xFFF9_F9F9),
                texto: color(0xCC00_0000),
                texto2: color(0x9E00_0000),
                texto3: color(0x7200_0000),
                texto_no: color(0x5C00_0000),
                control: color(0xB3FF_FFFF),
                control_encima: color(0x80F9_F9F9),
                control_pulsado: color(0x4DF9_F9F9),
                control_no: color(0x4DF9_F9F9),
                borde: color(0x0F00_0000),
                borde_abajo: color(0x1C00_0000),
                borde_campo: color(0x2800_0000),
                borde_fuerte: color(0x9C00_0000),
                sutil: color(0x0900_0000),
                sutil_pulsado: color(0x0600_0000),
                linea: color(0x1200_0000),
                pestana: color(0x80FF_FFFF),
                barra: color(0x7200_0000),
                enfasis: oscurecer(acento, 0.10),
                enfasis_texto: oscurecer(acento, 0.25),
                sobre_enfasis: color(0xFFFF_FFFF),
                peligro: color(0xFFC4_2B1C),
                sombra: color(0x3300_0000),
                atencion: color(0x80F6_F6F6),
                cuidado: color(0xFFFF_F4CE),
            }
        }
    }
}

pub const TRANSPARENTE: Color = color(0);
pub const BLANCO: Color = color(0xFFFF_FFFF);
/// Los filos de arriba y de abajo de los botones de color.
pub const FILO_CLARO: Color = color(0x14FF_FFFF);
pub const FILO_OSCURO: Color = color(0x6600_0000);
pub const ROJO_CERRAR: Color = color(0xFFC4_2B1C);

/// El color de énfasis con menos brillo (HSV), sin cambiar el tono ni la saturación.
fn oscurecer(c: Color, cuanto: f32) -> Color {
    let brillo = c.r.max(c.g).max(c.b).max(0.01);
    let k = ((brillo - cuanto) / brillo).max(0.0);
    Color {
        r: c.r * k,
        g: c.g * k,
        b: c.b * k,
        a: c.a,
    }
}

/// El mismo color con menos opacidad.
pub fn suave(c: Color, opacidad: f32) -> Color {
    Color {
        a: c.a * opacidad,
        ..c
    }
}
