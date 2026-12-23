//! Módulos de Python (PyJWT, requests…) de cada entorno, vía pip.
//!
//! "pip install --upgrade X" no mira si otros módulos dependen de X, así que no se actualiza módulo a módulo:
//!  1. Al cargar se pide a pip un plan conjunto (--dry-run) con TODOS los módulos del entorno: pip calcula la
//!     combinación más nueva en la que todo encaja. Lo que no pueda llegar a la última versión queda como 🔶 (hasta
//!     una intermedia) o ⛔ (ninguna), con el motivo.
//!  2. Las builds de PyTorch (torch 2.11.0+cu128) se actualizan desde su índice, saltando a una variante de CUDA más
//!     nueva si hace falta y el driver la admite, para no perder la GPU.
//!  3. Se instala todo el plan en una sola orden de pip (pip resuelve el orden). Después "pip check"; si algo falla,
//!     se vuelve a las versiones anteriores (ver [`actualizar`]).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use regex::Regex;
use serde::Deserialize;
use serde_json::Value;

use super::python::Entorno;
use super::{planes, pytorch};
use crate::modelo::{Fuente, Paquete, Seguridad, version};
use crate::procesos::{self, Salida};
use crate::util::canonico;

#[derive(Deserialize, Clone)]
struct Elemento {
    name: String,
    version: String,
    latest_version: Option<String>,
}

/// Datos del último plan de cada entorno (por ruta de python.exe), necesarios al actualizar.
#[derive(Clone, Default)]
pub struct PlanEntorno {
    pub etiqueta: String,
    /// Índice de PyTorch de la variante elegida (si hay builds de PyTorch).
    pub indice_extra: Option<String>,
    /// Builds de PyTorch con actualización: se instalan siempre juntas ("torch==2.14.1+cu130").
    pub builds: Vec<String>,
}

pub fn planes_de_entornos() -> &'static Mutex<HashMap<String, PlanEntorno>> {
    static PLANES: OnceLock<Mutex<HashMap<String, PlanEntorno>>> = OnceLock::new();
    PLANES.get_or_init(Mutex::default)
}

/// Para cada módulo con actualización, lista qué módulos instalados no aceptan la versión nueva. Solo sirve para
/// explicar al usuario por qué algo no llega a la última versión. Lee {nombre: versión_nueva} de LATEST y escribe
/// {nombre_normalizado: [motivos]}.
const CONFLICTOS: &str = r#"
import json
from importlib.metadata import distributions
try:
    from pip._vendor.packaging.requirements import Requirement
    from pip._vendor.packaging.utils import canonicalize_name as cn
except ImportError:
    from packaging.requirements import Requirement
    from packaging.utils import canonicalize_name as cn

latest = {cn(k): v for k, v in json.loads(LATEST).items()}
blockers = {}
for d in distributions():
    for r in d.requires or []:
        try:
            req = Requirement(r)
            if req.marker and not req.marker.evaluate({"extra": ""}):
                continue
        except Exception:
            continue
        key = cn(req.name)
        if key in latest and not req.specifier.contains(latest[key], prereleases=True):
            blockers.setdefault(key, []).append(f"{d.metadata['Name']} exige {req.name}{req.specifier}")
print(json.dumps(blockers))
"#;

/// Carga los módulos de varios entornos en paralelo. Si uno falla (p. ej. un venv roto) se muestran los demás y su
/// error va en la lista de errores.
pub fn cargar(entornos: &[Entorno], fuente: Fuente) -> (Vec<Paquete>, Vec<String>) {
    let resultados: Vec<Result<Vec<Paquete>, String>> = std::thread::scope(|hilos| {
        let tareas: Vec<_> = entornos
            .iter()
            .map(|e| hilos.spawn(move || cargar_entorno(e, fuente)))
            .collect();
        tareas
            .into_iter()
            .map(|t| {
                t.join()
                    .unwrap_or_else(|_| Err(t!("error inesperado", "unexpected error").to_owned()))
            })
            .collect()
    });
    let mut paquetes = Vec::new();
    let mut errores = Vec::new();
    for (entorno, resultado) in entornos.iter().zip(resultados) {
        match resultado {
            Ok(p) => paquetes.extend(p),
            Err(e) => errores.push(format!("{}: {e}", entorno.etiqueta)),
        }
    }
    (paquetes, errores)
}

fn pip(python: &Path, argumentos: &[&str]) -> Result<Salida, String> {
    let mut todos = vec!["-m", "pip"];
    todos.extend_from_slice(argumentos);
    todos.push("--disable-pip-version-check");
    procesos::ejecutar(python, &todos, procesos::CONSULTA, None).map_err(String::from)
}

fn leer_lista(json: &str) -> Vec<Elemento> {
    serde_json::from_str(json.trim()).unwrap_or_default()
}

fn cargar_entorno(entorno: &Entorno, fuente: Fuente) -> Result<Vec<Paquete>, String> {
    let python = entorno.python.as_path();
    // Todo lo que no depende entre sí va en paralelo:
    //   pip list ──┬── builds de PyTorch (consultas a sus índices)
    //   --outdated ┤   (consulta PyPI, el paso más lento antes del plan)
    //   pip inspect┘
    //            └──→ plan conjunto ‖ motivos de conflicto
    let (lista, desactualizados, desde_url) = std::thread::scope(|hilos| {
        let desactualizados = hilos.spawn(|| pip(python, &["list", "--format=json", "--outdated"]));
        let desde_url = hilos.spawn(|| instalados_desde_url(python));
        let lista = pip(python, &["list", "--format=json"]);
        (
            lista,
            desactualizados
                .join()
                .unwrap_or_else(|_| Err(String::new())),
            desde_url.join().unwrap_or_default(),
        )
    });
    let lista = lista?;
    if !lista.exito() {
        return Err(lista.resumen_error());
    }
    let instalados = leer_lista(&lista.salida);
    let builds: Vec<Elemento> = instalados
        .iter()
        .filter(|p| p.version.contains('+'))
        .cloned()
        .collect();

    // Si falla la comprobación de actualizaciones (sin red, p. ej.) se muestra igualmente la lista.
    let mut ultimas: HashMap<String, String> = match desactualizados {
        Ok(s) if s.exito() => leer_lista(&s.salida)
            .into_iter()
            .filter(|p| !p.version.contains('+')) // Para las builds de PyTorch, PyPI no es la referencia.
            .filter_map(|p| Some((canonico(&p.name), p.latest_version?)))
            .collect(),
        _ => HashMap::new(),
    };
    let locales = builds_locales(entorno, &builds);
    for (clave, version) in &locales.ultimas {
        ultimas.insert(clave.clone(), version.clone());
    }

    let (plan, conflictos) = std::thread::scope(|hilos| {
        let conflictos = hilos.spawn(|| conflictos(python, &ultimas));
        let plan = if ultimas.is_empty() {
            Ok(HashMap::new())
        } else {
            calcular_plan(entorno, &instalados, &locales, &desde_url, &ultimas)
        };
        (plan, conflictos.join().unwrap_or_default())
    });
    let (plan, error_plan) = match plan {
        Ok(p) => (Some(p), None),
        Err(e) => (None, Some(e)),
    };

    if let Ok(mut planes) = planes_de_entornos().lock() {
        planes.insert(
            python.to_string_lossy().to_lowercase(),
            PlanEntorno {
                etiqueta: entorno.etiqueta.clone(),
                indice_extra: locales.indice.clone(),
                builds: plan
                    .as_ref()
                    .map(|plan| {
                        let mut b: Vec<String> = locales
                            .ultimas
                            .keys()
                            .filter_map(|k| plan.get(k).map(|v| format!("{k}=={v}")))
                            .collect();
                        b.sort();
                        b
                    })
                    .unwrap_or_default(),
            },
        );
    }

    Ok(instalados
        .into_iter()
        .map(|p| {
            let clave = canonico(&p.name);
            let disponible = ultimas.get(&clave).cloned();
            let destino = plan.as_ref().and_then(|plan| plan.get(&clave).cloned());
            let motivos = conflictos
                .get(&clave)
                .cloned()
                .or_else(|| locales.notas.get(&clave).map(|n| vec![n.clone()]));
            let (seguridad, nota) = evaluar(
                &p.version,
                disponible.as_deref(),
                destino.as_deref(),
                plan.is_none(),
                error_plan.as_deref(),
                motivos.as_deref(),
                locales.variante.as_deref(),
            );
            Paquete {
                id: Some(p.name.clone()),
                nombre: p.name,
                version: Some(p.version),
                // Si el plan cambia un módulo que no estaba desactualizado (ajuste de dependencias) también se muestra.
                disponible: disponible.clone().or_else(|| destino.clone()),
                destino_propio: destino,
                seguridad,
                nota,
                editor: Some(entorno.etiqueta.clone()),
                fuente: Some(fuente),
                dato: Some(python.to_string_lossy().into_owned()),
                desinstalable: true,
                actualizable: true,
                ..Default::default()
            }
        })
        .collect())
}

fn evaluar(
    actual: &str,
    disponible: Option<&str>,
    destino: Option<&str>,
    sin_plan: bool,
    error_plan: Option<&str>,
    motivos: Option<&[String]>,
    variante: Option<&str>,
) -> (Seguridad, Option<String>) {
    let motivos = motivos.filter(|m| !m.is_empty());
    if disponible.is_none() && destino.is_none() {
        // Build de PyTorch que no se ha podido resolver: se explica aunque no haya versión nueva.
        return match motivos {
            Some(m) if actual.contains('+') => (Seguridad::Segura, Some(m.join("; "))),
            _ => (Seguridad::Segura, None),
        };
    }
    if sin_plan {
        return (
            Seguridad::Bloqueada,
            Some(tf!(
                "No se pudo calcular un plan de actualización compatible: {}",
                "Could not work out a compatible update plan: {}",
                error_plan.unwrap_or_default()
            )),
        );
    }
    let por_que = motivos.map_or_else(
        || {
            t!(
                "pip no encuentra una combinación compatible con el resto del entorno",
                "pip cannot find a combination compatible with the rest of the environment"
            )
            .to_owned()
        },
        |m| m.join("; "),
    );
    let Some(destino) = destino else {
        return (
            Seguridad::Bloqueada,
            Some(tf!(
                "Ninguna versión más nueva es compatible: {por_que}.",
                "No newer version is compatible: {por_que}."
            )),
        );
    };
    let Some(disponible) = disponible else {
        return (
            Seguridad::Parcial,
            Some(tf!(
                "Ajuste de dependencias: el plan lo cambia a {destino} para que todo encaje.",
                "Dependency adjustment: the plan changes it to {destino} so that everything fits."
            )),
        );
    };
    if destino != disponible {
        return (
            Seguridad::Parcial,
            Some(tf!(
                "Solo puede llegar a {destino}; la {disponible} no es compatible: {por_que}.",
                "It can only reach {destino}; {disponible} is not compatible: {por_que}."
            )),
        );
    }
    if destino.contains('+') {
        return (
            Seguridad::Segura,
            Some(tf!(
                "Build de PyTorch: se actualiza desde su índice ({}), manteniendo el soporte de \
                 GPU.",
                "PyTorch build: updated from its own index ({}), keeping GPU support.",
                variante.unwrap_or_default()
            )),
        );
    }
    if version::es_mayor(Some(actual), Some(disponible)) {
        return (
            Seguridad::Mayor,
            Some(
                t!(
                    "Cambio de versión mayor: puede tener cambios incompatibles con tus scripts.",
                    "Major version change: it may break your scripts."
                )
                .to_owned(),
            ),
        );
    }
    (Seguridad::Segura, None)
}

// ---------------------------------------------------------------- Builds de PyTorch

#[derive(Default)]
struct Locales {
    /// Variante elegida (cu130…), o None si no hay builds de PyTorch.
    variante: Option<String>,
    /// Última versión en esa variante de cada build que puede subir.
    ultimas: HashMap<String, String>,
    /// Builds de PyTorch instaladas (nombre normalizado → versión).
    actuales: HashMap<String, String>,
    /// Builds que no se pueden gestionar y por qué.
    notas: HashMap<String, String>,
    /// Índice desde el que instalarlas (mini-índice local o, si falla, el de PyTorch).
    indice: Option<String>,
}

/// Elige la variante de PyTorch más moderna en la que existen TODAS las builds instaladas (torch, torchvision…
/// deben ir a juego) y que admite el driver de la GPU.
fn builds_locales(entorno: &Entorno, builds: &[Elemento]) -> Locales {
    if builds.is_empty() {
        return Locales::default();
    }
    let principal = builds
        .iter()
        .find(|b| canonico(&b.name) == "torch")
        .unwrap_or(&builds[0]);
    let variante_actual = pytorch::variante_de(&principal.version)
        .unwrap_or_default()
        .to_owned();
    let grupo: Vec<&Elemento> = builds
        .iter()
        .filter(|b| pytorch::variante_de(&b.version) == Some(variante_actual.as_str()))
        .collect();
    let mut notas: HashMap<String, String> = builds
        .iter()
        .filter(|b| pytorch::variante_de(&b.version) != Some(variante_actual.as_str()))
        .map(|b| {
            (
                canonico(&b.name),
                tf!(
                    "Build {} de una variante distinta a la de {} ({variante_actual}): \
                     actualízala a mano.",
                    "Build {} is a different variant from that of {} ({variante_actual}): update \
                     it by hand.",
                    b.version,
                    principal.name
                ),
            )
        })
        .collect();
    let actuales: HashMap<String, String> = grupo
        .iter()
        .map(|b| (canonico(&b.name), b.version.clone()))
        .collect();

    let candidatas = pytorch::candidatas(&variante_actual, pytorch::cuda_driver());
    if candidatas.is_empty() {
        for b in &grupo {
            notas.insert(
                canonico(&b.name),
                tf!(
                    "Build especial ({}) de origen desconocido: actualízala con el comando de su \
                     repositorio.",
                    "Special build ({}) of unknown origin: update it with the command from its \
                     repository.",
                    b.version
                ),
            );
        }
        return Locales {
            notas,
            ..Default::default()
        };
    }

    // Versiones de cada build en cada variante candidata (en paralelo: son consultas de red).
    let consultas: Vec<(&String, &Elemento)> = candidatas
        .iter()
        .flat_map(|v| grupo.iter().map(move |b| (v, *b)))
        .collect();
    let versiones: Vec<Option<String>> = std::thread::scope(|hilos| {
        let tareas: Vec<_> = consultas
            .iter()
            .map(|(v, b)| hilos.spawn(|| pytorch::ultima(&entorno.python, &b.name, v)))
            .collect();
        tareas
            .into_iter()
            .map(|t| t.join().unwrap_or(None))
            .collect()
    });
    let mut por_variante: HashMap<&String, HashMap<String, Option<String>>> = HashMap::new();
    for ((v, b), version) in consultas.iter().zip(versiones) {
        por_variante
            .entry(v)
            .or_default()
            .insert(canonico(&b.name), version);
    }

    // La mejor variante: todas las builds existen y la principal tiene la versión más alta. A igualdad, la de CUDA
    // más antigua (las candidatas van en orden ascendente): es la más compatible.
    let clave_principal = canonico(&principal.name);
    let mut elegida: Option<&String> = None;
    for v in &candidatas {
        let versiones = &por_variante[v];
        if versiones.values().any(Option::is_none) {
            continue;
        }
        let mejor = match elegida {
            None => true,
            Some(e) => {
                let nueva = versiones[&clave_principal].as_deref().unwrap_or_default();
                let actual = por_variante[e][&clave_principal]
                    .as_deref()
                    .unwrap_or_default();
                version::comparar(nueva, actual).is_gt()
            }
        };
        if mejor {
            elegida = Some(v);
        }
    }
    let Some(elegida) = elegida else {
        for b in &grupo {
            notas.insert(
                canonico(&b.name),
                tf!(
                    "No se encontró {} en los índices de PyTorch ({}).",
                    "{} was not found in the PyTorch indexes ({}).",
                    b.name,
                    candidatas.join(", ")
                ),
            );
        }
        return Locales {
            notas,
            ..Default::default()
        };
    };

    let ultimas: HashMap<String, String> = por_variante[elegida]
        .iter()
        .filter_map(|(k, v)| v.as_ref().map(|v| (k.clone(), v.clone())))
        .filter(|(k, v)| version::comparar(v, &actuales[k]).is_gt())
        .collect();
    let nombres: Vec<String> = actuales.keys().cloned().collect();
    // Si falla el mini-índice, el de PyTorch: más lento, pero funciona igual.
    let indice =
        pytorch::mini_indice(elegida, &nombres).unwrap_or_else(|_| pytorch::indice(elegida));
    Locales {
        variante: Some(elegida.clone()),
        ultimas,
        actuales,
        notas,
        indice: Some(indice),
    }
}

// ---------------------------------------------------------------- Plan conjunto

/// Pide a pip (--dry-run) la combinación más nueva de todo el entorno. Devuelve qué cambiaría (nombre normalizado →
/// versión nueva). Si nada ha cambiado desde el último cálculo, usa la caché.
///
/// `desde_url`: instalados desde una URL, git o en modo editable: no están en PyPI y harían fallar la resolución.
fn calcular_plan(
    entorno: &Entorno,
    instalados: &[Elemento],
    locales: &Locales,
    desde_url: &HashSet<String>,
    ultimas: &HashMap<String, String>,
) -> Result<HashMap<String, String>, String> {
    let mut pedidos: Vec<String> = instalados
        .iter()
        .filter(|p| !p.version.contains('+') && !desde_url.contains(&canonico(&p.name)))
        .map(|p| p.name.clone())
        .collect();

    // Las builds de PyTorch se fijan (a la nueva versión o a la actual) para que su índice las aporte y sus requisitos
    // (p. ej. setuptools<82) cuenten en el plan.
    let mut fijadas: Vec<String> = locales
        .actuales
        .iter()
        .map(|(k, v)| format!("{k}=={}", locales.ultimas.get(k).unwrap_or(v)))
        .collect();
    fijadas.sort();

    // La clave cubre todo lo que influye en el resultado: qué hay instalado, qué hay disponible y qué se pide.
    let mut partes = vec![
        entorno.python.to_string_lossy().into_owned(),
        locales.variante.clone().unwrap_or_default(),
    ];
    let mut instalado: Vec<String> = instalados
        .iter()
        .map(|p| format!("{}=={}", canonico(&p.name), p.version))
        .collect();
    instalado.sort();
    let mut disponible: Vec<String> = ultimas.iter().map(|(k, v)| format!("{k}>{v}")).collect();
    disponible.sort();
    let mut url: Vec<String> = desde_url.iter().map(|n| format!("url:{n}")).collect();
    url.sort();
    partes.extend(instalado);
    partes.extend(disponible);
    partes.extend(url);
    let clave = planes::clave(&partes);
    if let Some(guardado) = planes::leer(&clave) {
        return Ok(guardado);
    }

    let falta = Regex::new(
        r"(?:No matching distribution found for|Could not find a version that satisfies the requirement)\s+([A-Za-z0-9][A-Za-z0-9._-]*)",
    )
    .unwrap();
    for _ in 0..6 {
        let mut argumentos: Vec<String> = [
            "-m",
            "pip",
            "install",
            "--dry-run",
            "--upgrade",
            "--quiet",
            "--report",
            "-",
            "--disable-pip-version-check",
        ]
        .map(str::to_owned)
        .into();
        if let Some(indice) = &locales.indice {
            argumentos.push("--extra-index-url".to_owned());
            argumentos.push(indice.clone());
        }
        argumentos.extend(pedidos.iter().cloned());
        argumentos.extend(fijadas.iter().cloned());
        let salida = procesos::ejecutar(&entorno.python, &argumentos, procesos::CONSULTA, None)?;
        if salida.exito() {
            let plan = leer_informe(&salida.salida)?;
            planes::guardar(&clave, &plan);
            return Ok(plan);
        }
        // Un módulo que no está en ningún índice (instalado desde un .whl local, p. ej.): se excluye y se reintenta.
        let Some(c) = falta.captures(&salida.errores) else {
            return Err(salida.resumen_error());
        };
        let quitar = canonico(&c[1]);
        let antes = pedidos.len();
        pedidos.retain(|n| canonico(n) != quitar);
        if pedidos.len() == antes {
            return Err(salida.resumen_error());
        }
    }
    Err(t!(
        "demasiados módulos sin versión publicada en PyPI",
        "too many modules without a version published on PyPI"
    )
    .to_owned())
}

fn leer_informe(json: &str) -> Result<HashMap<String, String>, String> {
    let informe: Value = serde_json::from_str(json.trim()).map_err(|e| {
        tf!(
            "informe de pip inesperado: {e}",
            "unexpected pip report: {e}"
        )
    })?;
    Ok(informe["install"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| {
            Some((
                canonico(i["metadata"]["name"].as_str()?),
                i["metadata"]["version"].as_str()?.to_owned(),
            ))
        })
        .collect())
}

fn instalados_desde_url(python: &Path) -> HashSet<String> {
    let Ok(salida) = pip(python, &["inspect"]) else {
        return HashSet::new();
    };
    if !salida.exito() {
        return HashSet::new();
    }
    let Ok(datos) = serde_json::from_str::<Value>(&salida.salida) else {
        return HashSet::new();
    };
    datos["installed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d.get("direct_url").is_some())
        .filter_map(|d| d["metadata"]["name"].as_str().map(canonico))
        .collect()
}

fn conflictos(python: &Path, ultimas: &HashMap<String, String>) -> HashMap<String, Vec<String>> {
    if ultimas.is_empty() {
        return HashMap::new();
    }
    // Los datos van dentro del script como literal de cadena (una cadena JSON es un literal válido en Python).
    let json = serde_json::to_string(ultimas).unwrap_or_default();
    let script = format!(
        "LATEST = {}\n{}",
        serde_json::to_string(&json).unwrap_or_default(),
        CONFLICTOS.replace(" exige ", t!(" exige ", " requires "))
    );
    let Ok(salida) = procesos::python(python, &script) else {
        return HashMap::new();
    };
    if !salida.exito() {
        return HashMap::new();
    }
    serde_json::from_str::<HashMap<String, Vec<String>>>(salida.salida.trim())
        .map(|m| m.into_iter().map(|(k, v)| (canonico(&k), v)).collect())
        .unwrap_or_default()
}

// ---------------------------------------------------------------- Actualizar

/// Una sola orden de pip por entorno con todas las versiones del plan. Devuelve los fallos ("entorno (motivo)").
pub fn actualizar(paquetes: &[Paquete], fuente: Fuente, progreso: &dyn Fn(&str)) -> Vec<String> {
    let mut por_entorno: Vec<(String, Vec<&Paquete>)> = Vec::new();
    for p in paquetes.iter().filter(|p| p.aplicable()) {
        let python = p.dato.clone().unwrap_or_default();
        match por_entorno
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(&python))
        {
            Some((_, lista)) => lista.push(p),
            None => por_entorno.push((python, vec![p])),
        }
    }
    let mut fallos = Vec::new();
    for (python, lista) in por_entorno {
        let plan = planes_de_entornos()
            .lock()
            .ok()
            .and_then(|planes| planes.get(&python.to_lowercase()).cloned())
            .unwrap_or_else(|| PlanEntorno {
                etiqueta: lista[0].editor.clone().unwrap_or_else(|| python.clone()),
                ..Default::default()
            });
        let mut fijadas: Vec<String> = lista
            .iter()
            .map(|p| {
                format!(
                    "{}=={}",
                    canonico(p.id.as_deref().unwrap_or(&p.nombre)),
                    p.destino().unwrap_or_default()
                )
            })
            .collect();
        // torch y torchvision (etc.) deben ir a juego: si se actualiza una build de PyTorch, van todas.
        if lista
            .iter()
            .any(|p| p.destino().is_some_and(|d| d.contains('+')))
        {
            for b in &plan.builds {
                if !fijadas.contains(b) {
                    fijadas.push(b.clone());
                }
            }
        }
        progreso(&tf!(
            "{} · {}: instalando {} módulos en un solo paso (pip decide el orden; puede tardar si \
             hay descargas grandes)…",
            "{} · {}: installing {} modules in one step (pip decides the order; large downloads \
             may take a while)…",
            fuente.nombre(),
            plan.etiqueta,
            fijadas.len()
        ));
        if let Err(e) = transaccion(Path::new(&python), &fijadas, plan.indice_extra.as_deref()) {
            fallos.push(format!("{} ({e})", plan.etiqueta));
        }
    }
    fallos
}

fn versiones_instaladas(python: &Path) -> Result<HashMap<String, String>, String> {
    let salida = pip(python, &["list", "--format=json"])?;
    if !salida.exito() {
        return Err(salida.resumen_error());
    }
    Ok(leer_lista(&salida.salida)
        .into_iter()
        .map(|p| (canonico(&p.name), p.version))
        .collect())
}

/// Líneas de problemas que reporta "pip check" (vacío si todo está bien).
fn pip_check(python: &Path) -> HashSet<String> {
    match pip(python, &["check"]) {
        Ok(s) if !s.exito() => s
            .salida
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => HashSet::new(),
    }
}

/// Instala con pip (orden de instalación: hasta una hora).
fn pip_instalar(python: &Path, argumentos: &[String]) -> Result<Salida, String> {
    let mut todos: Vec<String> = vec!["-m".into(), "pip".into(), "install".into()];
    todos.extend(argumentos.iter().cloned());
    todos.push("--disable-pip-version-check".into());
    procesos::ejecutar(python, &todos, procesos::INSTALACION, None).map_err(String::from)
}

fn con_indice(indice: Option<&str>, resto: &[String]) -> Vec<String> {
    let mut argumentos = Vec::new();
    if let Some(indice) = indice {
        argumentos.push("--extra-index-url".to_owned());
        argumentos.push(indice.to_owned());
    }
    argumentos.extend(resto.iter().cloned());
    argumentos
}

/// Instala las versiones indicadas; si pip falla o "pip check" detecta problemas nuevos, deshace.
fn transaccion(python: &Path, fijadas: &[String], indice: Option<&str>) -> Result<(), String> {
    let antes = versiones_instaladas(python)?;
    let problemas_antes = pip_check(python);

    // Si se pasa de tiempo puede haber quedado a medias: se trata como un fallo y se revierte.
    let instalacion = pip_instalar(python, &con_indice(indice, fijadas));
    let error_instalacion = match &instalacion {
        Ok(s) if s.exito() => None,
        Ok(s) => Some(s.resumen_error()),
        Err(e) => Some(e.clone()),
    };

    // Paquetes repartidos en varias piezas que comparten archivos (PySide6 y sus módulos) pueden quedar incompletos:
    // al quitar la versión antigua de una pieza, pip borra archivos que ya eran de la nueva de otra. "pip check" no lo
    // detecta; se comprueba cada archivo y se reinstalan los afectados.
    let mut incompletos = if error_instalacion.is_none() {
        incompletos(python)
    } else {
        Vec::new()
    };
    if !incompletos.is_empty() {
        crate::registro::escribir(&tf!(
            "pip: paquetes con archivos borrados tras instalar, se reinstalan: {}",
            "pip: packages with files deleted after installing, reinstalling: {}",
            incompletos.join(", ")
        ));
        let mut argumentos = vec!["--force-reinstall".to_owned(), "--no-deps".to_owned()];
        argumentos.extend(con_indice(indice, &incompletos));
        let _ = pip_instalar(python, &argumentos);
        incompletos = self::incompletos(python);
    }

    let nuevos: Vec<String> = pip_check(python)
        .into_iter()
        .filter(|p| !problemas_antes.contains(p))
        .collect();
    if error_instalacion.is_none() && nuevos.is_empty() && incompletos.is_empty() {
        return Ok(());
    }

    let motivo = match (&error_instalacion, incompletos.is_empty()) {
        (Some(e), _) => tf!("pip falló: {e}", "pip failed: {e}"),
        (None, false) => tf!(
            "quedaron paquetes incompletos: {}",
            "some packages were left incomplete: {}",
            incompletos.join(", ")
        ),
        (None, true) => tf!("rompía: {}", "it broke: {}", nuevos[0]),
    };
    let sin_restaurar = volver_atras(python, &antes);
    let mut mensaje = tf!(
        "se ha revertido porque {motivo}",
        "rolled back because {motivo}"
    );
    if !sin_restaurar.is_empty() {
        mensaje.push_str(&tf!(
            ". ATENCIÓN: no se pudo restaurar {}",
            ". WARNING: could not restore {}",
            sin_restaurar.join(", ")
        ));
    }
    Err(mensaje)
}

/// Paquetes ("nombre==versión") a los que les falta algún archivo de los que pip registró al instalarlos.
fn incompletos(python: &Path) -> Vec<String> {
    const SCRIPT: &str = r#"
import json
from importlib.metadata import distributions
from pathlib import Path
rotos = []
for d in distributions():
    if any(not Path(d.locate_file(f)).exists() for f in (d.files or [])):
        rotos.append(f"{d.metadata['Name']}=={d.version}")
print(json.dumps(sorted(set(rotos))))
"#;
    procesos::python(python, SCRIPT)
        .ok()
        .filter(Salida::exito)
        .and_then(|s| serde_json::from_str(s.salida.trim()).ok())
        .unwrap_or_default()
}

/// Vuelve a las versiones de `antes`. Devuelve lo que no se pudo restaurar.
fn volver_atras(python: &Path, antes: &HashMap<String, String>) -> Vec<String> {
    let Ok(despues) = versiones_instaladas(python) else {
        return antes.iter().map(|(k, v)| format!("{k} {v}")).collect();
    };
    let mut cambiados: Vec<(&String, &String)> = antes
        .iter()
        .filter(|(k, v)| despues.get(*k) != Some(*v))
        .collect();
    if cambiados.is_empty() {
        return Vec::new();
    }
    cambiados.sort();

    // Las builds de PyTorch se restauran desde el índice de su variante original.
    let mut argumentos = vec!["--no-deps".to_owned()];
    let mut variantes: Vec<&str> = cambiados
        .iter()
        .filter_map(|(_, v)| pytorch::variante_de(v))
        .collect();
    variantes.sort();
    variantes.dedup();
    for variante in variantes {
        argumentos.push("--extra-index-url".to_owned());
        argumentos.push(pytorch::indice(variante));
    }
    argumentos.extend(cambiados.iter().map(|(k, v)| format!("{k}=={v}")));
    if pip_instalar(python, &argumentos).is_ok_and(|s| s.exito()) {
        return Vec::new();
    }
    let final_ = versiones_instaladas(python).unwrap_or_default();
    cambiados
        .into_iter()
        .filter(|(k, v)| final_.get(*k) != Some(*v))
        .map(|(k, v)| format!("{k} {v}"))
        .collect()
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn evalua_cada_caso() {
        assert_eq!(
            evaluar("1.0", None, None, false, None, None, None).0,
            Seguridad::Segura
        );
        assert_eq!(
            evaluar("1.0", Some("1.1"), None, true, Some("x"), None, None).0,
            Seguridad::Bloqueada
        );
        assert_eq!(
            evaluar("1.0", Some("1.1"), None, false, None, None, None).0,
            Seguridad::Bloqueada
        );
        assert_eq!(
            evaluar("1.0", None, Some("1.1"), false, None, None, None).0,
            Seguridad::Parcial
        );
        let (s, nota) = evaluar(
            "1.0",
            Some("1.2"),
            Some("1.1"),
            false,
            None,
            Some(&["a exige x<1.2".to_owned()]),
            None,
        );
        assert_eq!(s, Seguridad::Parcial);
        assert!(nota.unwrap().contains("a exige x<1.2"));
        assert_eq!(
            evaluar("1.0", Some("2.0"), Some("2.0"), false, None, None, None).0,
            Seguridad::Mayor
        );
        assert_eq!(
            evaluar(
                "2.1+cu128",
                Some("2.4+cu130"),
                Some("2.4+cu130"),
                false,
                None,
                None,
                Some("cu130")
            )
            .0,
            Seguridad::Segura
        );
    }

    #[test]
    fn lee_el_informe() {
        let plan = leer_informe(
            r#"{"install":[{"metadata":{"name":"Huggingface_Hub","version":"1.0"}}]}"#,
        )
        .unwrap();
        assert_eq!(plan["huggingface-hub"], "1.0");
    }
}

#[cfg(test)]
mod pruebas_reales {
    use super::*;

    /// Venv desechable con versiones viejas: el motor lo carga, calcula el plan y lo actualiza de verdad.
    /// Necesita Python y red: `cargo test -- --ignored venv_de_verdad`.
    #[test]
    #[ignore]
    fn venv_de_verdad() {
        let raiz = std::env::temp_dir().join(format!("wg-venv-{}", crate::util::aleatorio()));
        let global = super::super::python::globales()
            .into_iter()
            .next()
            .expect("hace falta Python");
        let creado = procesos::ejecutar(
            &global.python,
            &["-m", "venv", &raiz.to_string_lossy()],
            procesos::INSTALACION,
            None,
        )
        .unwrap();
        assert!(creado.exito(), "{}", creado.resumen_error());
        let python = raiz.join("Scripts").join("python.exe");
        let viejos =
            pip_instalar(&python, &["six==1.15.0".to_owned(), "idna==3.6".to_owned()]).unwrap();
        assert!(viejos.exito(), "{}", viejos.resumen_error());

        let entorno = Entorno {
            etiqueta: "venv prueba".to_owned(),
            python: python.clone(),
        };
        let paquetes = cargar_entorno(&entorno, Fuente::PipVenv).unwrap();
        let six = paquetes
            .iter()
            .find(|p| p.nombre == "six")
            .expect("six instalado");
        assert!(
            six.tiene_actualizacion(),
            "six 1.15 debería tener actualización"
        );

        let objetivos: Vec<Paquete> = paquetes.into_iter().filter(Paquete::aplicable).collect();
        let fallos = actualizar(&objetivos, Fuente::PipVenv, &|t| eprintln!("{t}"));
        let despues = versiones_instaladas(&python).unwrap();
        let _ = std::fs::remove_dir_all(&raiz);
        assert!(fallos.is_empty(), "{fallos:?}");
        assert_ne!(despues["six"], "1.15.0");
        assert_ne!(despues["idna"], "3.6");
    }

    /// Si pip no puede instalar algo, se vuelve a lo que había.
    #[test]
    #[ignore]
    fn vuelve_atras_si_falla() {
        let raiz = std::env::temp_dir().join(format!("wg-venv-{}", crate::util::aleatorio()));
        let global = super::super::python::globales()
            .into_iter()
            .next()
            .expect("hace falta Python");
        assert!(
            procesos::ejecutar(
                &global.python,
                &["-m", "venv", &raiz.to_string_lossy()],
                procesos::INSTALACION,
                None
            )
            .unwrap()
            .exito()
        );
        let python = raiz.join("Scripts").join("python.exe");
        assert!(
            pip_instalar(&python, &["six==1.15.0".to_owned()])
                .unwrap()
                .exito()
        );

        // six a una versión nueva junto con un paquete que no existe: pip falla y no debe quedar nada cambiado.
        let resultado = transaccion(
            &python,
            &[
                "six==1.16.0".to_owned(),
                "wingestor-no-existe-xyz==1.0".to_owned(),
            ],
            None,
        );
        let despues = versiones_instaladas(&python).unwrap();
        let _ = std::fs::remove_dir_all(&raiz);
        assert!(resultado.unwrap_err().contains("se ha revertido"));
        assert_eq!(despues["six"], "1.15.0");
    }
}
