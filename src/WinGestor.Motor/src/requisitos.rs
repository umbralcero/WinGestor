//! Lo que necesita WinGestor para funcionar: lo comprueba (y lo instala si se pide) la configuración del primer inicio,
//! con la orden `requisitos` de la ventana.

use std::collections::HashMap;

use serde_json::{Value, json};
use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;

use crate::procesos::{self, INSTALACION, Salida};

/// winget no se puede instalar desde aquí: se abre su página en Microsoft Store.
const TIENDA_WINGET: &str = "ms-windows-store://pdp/?productid=9NBLGGH4NNS1";

struct Requisito {
    nombre: &'static str,
    obligatorio: bool,
    /// Lo que se muestra: la versión si se cumple o qué falta si no.
    comprobar: fn() -> Result<String, String>,
    instalar: Option<fn() -> Result<(), String>>,
    /// Página para instalarlo a mano.
    tienda: Option<&'static str>,
}

fn todos() -> [Requisito; 6] {
    [
        Requisito {
            nombre: t!(
                "Windows 10 (versión 2004) o Windows 11",
                "Windows 10 (version 2004) or Windows 11"
            ),
            obligatorio: true,
            comprobar: windows,
            instalar: None,
            tienda: None,
        },
        Requisito {
            nombre: t!(
                "winget (Instalador de aplicación)",
                "winget (App Installer)"
            ),
            obligatorio: true,
            comprobar: || {
                version("winget.exe", &["--version"]).ok_or_else(|| {
                    t!(
                        "No está instalado. Instala «Instalador de aplicación» desde Microsoft \
                         Store.",
                        "Not installed. Install “App Installer” from Microsoft Store."
                    )
                    .into()
                })
            },
            instalar: None,
            tienda: Some(TIENDA_WINGET),
        },
        Requisito {
            nombre: "PowerShell 7",
            obligatorio: true,
            comprobar: || {
                version(
                    "pwsh.exe",
                    &[
                        "-NoProfile",
                        "-Command",
                        "$PSVersionTable.PSVersion.ToString()",
                    ],
                )
                .ok_or_else(|| t!("No está instalado.", "Not installed.").into())
            },
            instalar: Some(instalar_powershell),
            tienda: None,
        },
        Requisito {
            nombre: t!(
                "Módulo Microsoft.WinGet.Client",
                "Microsoft.WinGet.Client module"
            ),
            obligatorio: true,
            comprobar: || {
                let orden = "(Get-Module -ListAvailable Microsoft.WinGet.Client | Sort-Object Version -Descending | \
                             Select-Object -First 1).Version.ToString()";
                version("pwsh.exe", &["-NoProfile", "-Command", orden]).ok_or_else(|| {
                    t!(
                        "No está instalado (lo usa WinGestor para hablar con winget).",
                        "Not installed (WinGestor uses it to talk to winget)."
                    )
                    .into()
                })
            },
            instalar: Some(instalar_modulo),
            tienda: None,
        },
        Requisito {
            nombre: t!("Python (opcional)", "Python (optional)"),
            obligatorio: false,
            comprobar: || {
                version("py.exe", &["--version"])
                    .map(|v| {
                        tf!(
                            "{v} · se gestionarán sus módulos",
                            "{v} · its modules will be managed"
                        )
                    })
                    .ok_or_else(|| {
                        t!(
                            "No encontrado: no se mostrarán módulos de Python.",
                            "Not found: Python modules will not be shown."
                        )
                        .into()
                    })
            },
            instalar: None,
            tienda: None,
        },
        Requisito {
            nombre: t!("Node.js (opcional)", "Node.js (optional)"),
            obligatorio: false,
            comprobar: || {
                procesos::en_path("npm.cmd")
                    .map(|_| {
                        t!(
                            "Encontrado · se gestionarán los paquetes globales de npm",
                            "Found · global npm packages will be managed"
                        )
                        .into()
                    })
                    .ok_or_else(|| {
                        t!(
                            "No encontrado: no se mostrarán paquetes de npm.",
                            "Not found: npm packages will not be shown."
                        )
                        .into()
                    })
            },
            instalar: None,
            tienda: None,
        },
    ]
}

fn windows() -> Result<String, String> {
    let mut v = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: estructura propia con su tamaño.
    unsafe { RtlGetVersion(&mut v) };
    let n = v.dwBuildNumber;
    if n >= 19041 {
        Ok(tf!("Compilación {n}", "Build {n}"))
    } else {
        Err(tf!(
            "Compilación {n}: WinGestor necesita la 19041 o posterior. Actualiza Windows.",
            "Build {n}: WinGestor needs 19041 or later. Update Windows."
        ))
    }
}

/// Lo que escribe el programa, si está y termina bien.
fn version(exe: &str, argumentos: &[&str]) -> Option<String> {
    procesos::probar(exe, argumentos)
        .filter(Salida::exito)
        .map(|s| s.salida.trim().to_owned())
        .filter(|t| !t.is_empty())
}

fn instalado(s: &Salida) -> Result<(), String> {
    if s.exito() {
        Ok(())
    } else {
        Err(s.resumen_error())
    }
}

fn instalar_powershell() -> Result<(), String> {
    let argumentos = [
        "install",
        "--id",
        "Microsoft.PowerShell",
        "--exact",
        "--source",
        "winget",
        "--accept-package-agreements",
        "--accept-source-agreements",
        "--disable-interactivity",
    ];
    instalado(&procesos::ejecutar(
        "winget.exe",
        &argumentos,
        INSTALACION,
        None,
    )?)?;
    procesos::refrescar_path(); // pwsh.exe acaba de entrar en el PATH del sistema.
    Ok(())
}

fn instalar_modulo() -> Result<(), String> {
    instalado(&procesos::powershell(
        "Install-PSResource Microsoft.WinGet.Client -Scope CurrentUser -TrustRepository",
        INSTALACION,
    )?)
}

/// Comprueba los requisitos en orden (el módulo necesita PowerShell 7) y, con `instalar`, instala antes lo que falte.
/// Manda un evento por cada cambio; al final dice si falta algo y si se puede instalar desde aquí.
pub fn atender(instalar: bool, evento: &dyn Fn(Value)) -> Value {
    atender_estos(&todos(), instalar, evento)
}

fn atender_estos(lista: &[Requisito], instalar: bool, evento: &dyn Fn(Value)) -> Value {
    let avisar = |i: usize, estado: &str, detalle: &str| {
        evento(json!({
            "Tipo": "requisito",
            "Indice": i,
            "Nombre": lista[i].nombre,
            "Estado": estado,
            "Detalle": detalle,
        }));
    };
    let mut fallos: HashMap<usize, String> = HashMap::new();
    if instalar {
        for (i, r) in lista.iter().enumerate() {
            let Some(f) = r.instalar.filter(|_| (r.comprobar)().is_err()) else {
                continue;
            };
            avisar(
                i,
                "instalando",
                t!(
                    "Instalando… (puede aparecer un aviso de Windows pidiendo permiso)",
                    "Installing… (Windows may ask for permission)"
                ),
            );
            if let Err(e) = f() {
                fallos.insert(i, e);
            }
        }
    }
    for i in 0..lista.len() {
        avisar(i, "comprobando", t!("Comprobando…", "Checking…"));
    }
    let (mut faltan, mut a_mano, mut se_puede, mut tienda) = (false, false, false, None);
    for (i, r) in lista.iter().enumerate() {
        match (r.comprobar)() {
            Ok(detalle) => avisar(i, "bien", &detalle),
            Err(detalle) if !r.obligatorio => avisar(i, "opcional", &detalle),
            Err(detalle) => {
                faltan = true;
                se_puede |= r.instalar.is_some();
                a_mano |= r.instalar.is_none();
                if let Some(t) = r.tienda {
                    tienda = Some(json!({"Nombre": r.nombre, "Pagina": t}));
                }
                match fallos.get(&i) {
                    Some(e) => avisar(
                        i,
                        "fallo",
                        &tf!("No se pudo instalar: {e}", "Could not install: {e}"),
                    ),
                    None => avisar(i, "falta", &detalle),
                }
            }
        }
    }
    json!({"Faltan": faltan, "AMano": a_mano, "SePuedeInstalar": se_puede, "Tienda": tienda})
}

#[cfg(test)]
mod pruebas {
    use std::cell::RefCell;

    use super::*;

    fn requisito(
        nombre: &'static str,
        obligatorio: bool,
        comprobar: fn() -> Result<String, String>,
        instalar: Option<fn() -> Result<(), String>>,
    ) -> Requisito {
        Requisito {
            nombre,
            obligatorio,
            comprobar,
            instalar,
            tienda: None,
        }
    }

    fn estados(lista: &[Requisito], instalar: bool) -> (Vec<String>, Value) {
        let vistos = RefCell::new(Vec::new());
        let fin = atender_estos(lista, instalar, &|e| {
            if e["Estado"] != "comprobando" {
                vistos.borrow_mut().push(format!(
                    "{}: {} {}",
                    e["Nombre"].as_str().unwrap(),
                    e["Estado"].as_str().unwrap(),
                    e["Detalle"].as_str().unwrap()
                ));
            }
        });
        (vistos.into_inner(), fin)
    }

    #[test]
    fn dice_lo_que_falta_y_conserva_el_fallo() {
        let lista = [
            requisito("a", true, || Ok("1".into()), None),
            requisito(
                "b",
                true,
                || Err("no está".into()),
                Some(|| Err("sin red".into())),
            ),
            requisito("c", false, || Err("sin c".into()), None),
        ];
        let (vistos, fin) = estados(&lista, false);
        assert_eq!(
            vistos,
            ["a: bien 1", "b: falta no está", "c: opcional sin c"]
        );
        assert_eq!(fin["Faltan"], true);
        assert_eq!(
            (&fin["SePuedeInstalar"], &fin["AMano"]),
            (&json!(true), &json!(false))
        );

        let (vistos, _) = estados(&lista, true);
        assert!(vistos[0].starts_with("b: instalando"));
        assert_eq!(vistos[2], "b: fallo No se pudo instalar: sin red");

        let (_, fin) = estados(&lista[..1], true);
        assert_eq!(fin["Faltan"], false);
    }

    #[test]
    fn windows_se_reconoce() {
        assert!(windows().unwrap().starts_with("Compilación "));
    }
}
