//! Todas las fuentes de paquetes y las operaciones comunes sobre ellas. Lo usan la comprobación del icono y la
//! ventana, para que las dos vean y actualicen exactamente lo mismo.

use std::path::PathBuf;

use crate::ajustes::Ajustes;
use crate::fuentes::{npm, pip, powershell, python, registro, store, winget};
use crate::fusion;
use crate::ignoradas;
use crate::modelo::{Fuente, Paquete};
use crate::osv;
use crate::procesos;

/// Resultado de cargar: los paquetes (ya fusionados) y los errores de cada fuente ("pip: motivo").
pub struct Carga {
    pub paquetes: Vec<Paquete>,
    pub errores: Vec<String>,
}

/// Carga una fuente. Las fuentes con varias partes (entornos de Python) devuelven lo que sí han podido cargar.
pub fn cargar_fuente(fuente: Fuente, proyectos: &[PathBuf]) -> (Vec<Paquete>, Vec<String>) {
    let resultado = match fuente {
        Fuente::Winget => winget::cargar(),
        Fuente::Registro => registro::cargar(),
        Fuente::Store => store::cargar(),
        Fuente::Npm => npm::cargar(),
        Fuente::PowerShell => powershell::cargar(),
        Fuente::Pip | Fuente::PipVenv => {
            let entornos = if fuente == Fuente::Pip {
                python::globales()
            } else {
                python::venvs(proyectos)
            };
            let (paquetes, errores) = pip::cargar(&entornos, fuente);
            return (
                paquetes,
                errores
                    .into_iter()
                    .map(|e| format!("{}: {e}", fuente.rotulo()))
                    .collect(),
            );
        }
    };
    match resultado {
        Ok(paquetes) => (paquetes, Vec::new()),
        Err(e) => (Vec::new(), vec![format!("{}: {e}", fuente.rotulo())]),
    }
}

/// Todas las fuentes a la vez, ya fusionadas (sin duplicados registro/winget) y con los avisos de seguridad.
pub fn cargar_todo() -> Carga {
    cargar_por_partes(&|_, _| {})
}

/// Como [`cargar_todo`], pero cada vez que termina una fuente (menos la última) llama a `parcial` con lo cargado hasta
/// ese momento (fusionado) y las fuentes que faltan: la ventana lo va mostrando sin esperar a la más lenta (pip).
/// El registro y la Store no se muestran hasta que termina winget, para que no aparezcan programas repetidos.
pub fn cargar_por_partes(parcial: &(dyn Fn(Vec<Paquete>, Vec<Fuente>) + Sync)) -> Carga {
    let proyectos = python::carpetas_de_proyectos();
    let (envio, recepcion) = std::sync::mpsc::channel();
    let mut cargadas: Vec<(Fuente, Vec<Paquete>)> = Vec::new();
    let mut errores = Vec::new();
    std::thread::scope(|hilos| {
        for f in Fuente::TODAS {
            let envio = envio.clone();
            let proyectos = &proyectos;
            hilos.spawn(move || {
                let resultado = std::panic::catch_unwind(|| cargar_fuente(f, proyectos))
                    .unwrap_or_else(|_| {
                        (
                            Vec::new(),
                            vec![tf!(
                                "{}: error inesperado",
                                "{}: unexpected error",
                                f.rotulo()
                            )],
                        )
                    });
                let _ = envio.send((f, resultado));
            });
        }
        drop(envio);
        for (f, (paquetes, e)) in recepcion {
            cargadas.push((f, paquetes));
            errores.extend(e);
            let faltan: Vec<Fuente> = Fuente::TODAS
                .into_iter()
                .filter(|t| !cargadas.iter().any(|(c, _)| c == t))
                .collect();
            if faltan.is_empty() {
                continue;
            }
            let winget = cargadas.iter().any(|(c, _)| *c == Fuente::Winget);
            let visibles: Vec<Paquete> = cargadas
                .iter()
                .filter(|(c, _)| winget || !matches!(c, Fuente::Registro | Fuente::Store))
                .flat_map(|(_, p)| p.iter().cloned())
                .collect();
            let mut visibles = fusion::fusionar(visibles);
            ignoradas::marcar(&mut visibles);
            parcial(visibles, faltan);
        }
    });
    let mut paquetes = fusion::fusionar(cargadas.into_iter().flat_map(|(_, p)| p).collect());
    if Ajustes::cargar().check_vulnerabilities {
        osv::marcar(&mut paquetes);
    }
    // Al final: de lo ignorado también se dice si corrige vulnerabilidades.
    ignoradas::marcar(&mut paquetes);
    Carga { paquetes, errores }
}

/// Aplica las actualizaciones: cada fuente lo suyo, en bloque (pip y PowerShell resuelven el orden de dependencias).
/// Devuelve los fallos ("nombre (motivo)"). Los paquetes de winget pueden cambiar de ámbito (equipo → usuario).
pub fn actualizar(
    objetivos: &mut [Paquete],
    elevado: Option<&dyn winget::Elevado>,
    sin_elevado: &str,
    progreso: &dyn Fn(&str),
) -> Vec<String> {
    let mut fallos = Vec::new();
    for fuente in Fuente::TODAS {
        let mut suyos: Vec<Paquete> = objetivos
            .iter()
            .filter(|p| p.fuente() == fuente)
            .cloned()
            .collect();
        if suyos.is_empty() {
            continue;
        }
        suyos.sort_by_key(|p| p.nombre.to_lowercase());
        fallos.extend(match fuente {
            Fuente::Winget => {
                let f = winget::actualizar(&mut suyos, elevado, sin_elevado, progreso);
                // El ámbito puede haberse corregido (SYSTEM no lo veía: era del usuario).
                for nuevo in &suyos {
                    if let Some(p) = objetivos
                        .iter_mut()
                        .find(|p| p.fuente() == fuente && p.id == nuevo.id)
                    {
                        p.equipo = nuevo.equipo;
                    }
                }
                f
            }
            Fuente::Pip | Fuente::PipVenv => pip::actualizar(&suyos, fuente, progreso),
            Fuente::Npm => npm::actualizar(&suyos, progreso),
            Fuente::PowerShell => powershell::actualizar(&suyos, progreso),
            // El registro y la Store solo listan (lo que tiene actualización lo aporta winget).
            Fuente::Registro | Fuente::Store => Vec::new(),
        });
    }
    fallos
}

/// Error de [`desinstalar`] cuando el usuario rechaza el aviso de permisos de Windows.
pub const CANCELADA: &str = "cancelada";

/// Desinstala un paquete con la herramienta de su fuente.
pub fn desinstalar(p: &Paquete) -> Result<(), String> {
    let id = p.id.as_deref().unwrap_or(&p.nombre);
    let dato = p.dato.as_deref().unwrap_or_default();
    let salida = match p.fuente() {
        Fuente::Winget => return winget::desinstalar(id, dato),
        Fuente::Registro => return registro::desinstalar(dato),
        Fuente::Store => return store::desinstalar(dato),
        Fuente::Pip | Fuente::PipVenv => procesos::ejecutar(
            dato,
            &[
                "-m",
                "pip",
                "uninstall",
                "--yes",
                id,
                "--disable-pip-version-check",
            ],
            procesos::INSTALACION,
            None,
        )?,
        Fuente::Npm => procesos::ejecutar(
            npm::npm().ok_or(t!("no se encontró npm", "npm was not found"))?,
            &["uninstall", "-g", id],
            procesos::INSTALACION,
            None,
        )?,
        Fuente::PowerShell => {
            if !matches!(dato, "CurrentUser" | "AllUsers") {
                return Err(t!("ámbito desconocido", "unknown scope").to_owned());
            }
            procesos::powershell(
                &format!(
                    "Uninstall-PSResource -Name {} -Version {} -Scope {dato}",
                    procesos::ps_comillas(id),
                    procesos::ps_comillas(p.version.as_deref().unwrap_or_default())
                ),
                procesos::INSTALACION,
            )?
        }
    };
    if salida.exito() {
        Ok(())
    } else {
        Err(salida.resumen_error())
    }
}
