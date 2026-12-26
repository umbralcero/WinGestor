//! El motor de la ventana de WinGestor: `WinGestor.Motor.exe --ventana <tubería>`. La ventana solo muestra y
//! pregunta; todo lo demás (buscar actualizaciones, la IA, cerrar programas, actualizar, desinstalar, instalar) lo hace
//! este proceso, el mismo código que usa la comprobación en segundo plano.
//!
//! Conexión: la ventana crea la tubería `\\.\pipe\WinGestor.Ventana.<aleatorio>` (solo su usuario, solo local, primera
//! instancia), lanza este proceso y solo acepta su conexión (por PID). Este proceso comprueba que quien la atiende es
//! `WinGestor.exe` de su carpeta. El otro extremo es `src/WinGestor.Ventana/src/motor.rs`: han de cambiar a la vez.
//!
//! Protocolo: JSON por línea. Primero el saludo `{"Tipo":"hola","Version":N}`. La ventana manda órdenes
//! `{"N":1,"Orden":"cargar",…}`; cada una se atiende en su hilo y contesta con eventos del mismo `N`:
//! `{"N":1,"Tipo":"progreso","Texto":…}`, `{"N":1,"Tipo":"lista",…}` y, al final, `{"N":1,"Tipo":"fin",…}` (con
//! `"Error"` si ha fallado). Los paquetes se identifican por su posición en la última lista completa (`Indice`).
//! Al cerrarse la ventana se termina lo que esté en marcha y se sale.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use regex::Regex;
use serde::Serialize;
use serde_json::{Value, json};

use crate::abiertos::{self, Abierta};
use crate::ajustes::{Ajustes, Ia};
use crate::app;
use crate::ayudante::{self, Ayudante};
use crate::bloqueo::Bloqueo;
use crate::catalogo;
use crate::fuentes::winget::{self, Elevado};
use crate::ia;
use crate::ignoradas::{self, Ignorada};
use crate::lista;
use crate::modelo::{Fuente, Paquete};
use crate::registro;
use crate::requisitos;
use crate::servicio;
use crate::tuberia::Tuberia;
use crate::util;
use crate::versiones;

/// Versión del protocolo: igual que `PROTOCOLO` en motor.rs de la ventana (súbela en los dos a la vez).
pub const PROTOCOLO: u64 = 3;

/// El ayudante con permisos de administrador (para los programas de todo el equipo, si no está el servicio).
enum EstadoAyudante {
    /// No se ha lanzado (está el servicio de WinGestor, que no necesita avisos de UAC).
    SinLanzar,
    Lanzando,
    Listo(Arc<Ayudante>),
    /// No está disponible, y por qué ("no se aceptó el aviso de permisos…").
    Falta(String),
}

struct Sesion {
    tuberia: Tuberia,
    escritura: Mutex<()>,
    /// La última lista completa: las órdenes se refieren a sus paquetes por su posición.
    paquetes: Mutex<Vec<Paquete>>,
    /// Programas abiertos de la última búsqueda (`abiertos`), con el índice de su paquete.
    abiertas: Mutex<Vec<(usize, Abierta)>>,
    /// La versión nueva de WinGestor que se ha encontrado (`app-buscar`).
    app: Mutex<Option<app::Version>>,
    ayudante: Mutex<EstadoAyudante>,
    /// Órdenes en marcha: al cerrarse la ventana se espera a que terminen.
    activas: AtomicUsize,
}

impl Sesion {
    fn enviar(&self, valor: &Value) {
        let _escritura = self.escritura.lock().unwrap_or_else(|e| e.into_inner());
        // Si falla, la ventana se ha cerrado: lo que esté en marcha termina y el proceso sale.
        let _ = self.tuberia.enviar(valor);
    }

    /// Lanza el ayudante si aún no se ha lanzado.
    fn lanzar_ayudante(self: &Arc<Self>) {
        {
            let mut estado = self.ayudante.lock().unwrap_or_else(|e| e.into_inner());
            if !matches!(*estado, EstadoAyudante::SinLanzar) {
                return;
            }
            *estado = EstadoAyudante::Lanzando;
        }
        let sesion = Arc::clone(self);
        std::thread::spawn(move || {
            let estado = match Ayudante::lanzar() {
                Ok(a) => EstadoAyudante::Listo(Arc::new(a)),
                Err(e) => EstadoAyudante::Falta(e),
            };
            *sesion.ayudante.lock().unwrap_or_else(|e| e.into_inner()) = estado;
        });
    }

    /// El ayudante (esperando a que se acepte o rechace el aviso si aún está pendiente) o por qué no lo hay. Con
    /// `lanzar_si_falta`, si no se había lanzado (porque está el servicio), se lanza ahora.
    fn ayudante(self: &Arc<Self>, lanzar_si_falta: bool) -> Result<Arc<Ayudante>, String> {
        if lanzar_si_falta {
            self.lanzar_ayudante();
        }
        loop {
            match &*self.ayudante.lock().unwrap_or_else(|e| e.into_inner()) {
                EstadoAyudante::Listo(a) => return Ok(Arc::clone(a)),
                EstadoAyudante::Falta(motivo) => return Err(motivo.clone()),
                EstadoAyudante::SinLanzar => {
                    return Err(t!(
                        "el ayudante de administrador no se ha iniciado",
                        "the administrator helper has not started"
                    )
                    .to_owned());
                }
                EstadoAyudante::Lanzando => {}
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    fn ayudante_listo(&self) -> bool {
        matches!(
            *self.ayudante.lock().unwrap_or_else(|e| e.into_inner()),
            EstadoAyudante::Listo(_)
        )
    }

    /// Copia de los paquetes pedidos (con su índice). Error si alguno no existe (la lista ha cambiado).
    fn elegir(&self, indices: &[usize]) -> Result<Vec<(usize, Paquete)>, String> {
        let paquetes = self.paquetes.lock().unwrap_or_else(|e| e.into_inner());
        indices
            .iter()
            .map(|&i| {
                paquetes.get(i).map(|p| (i, p.clone())).ok_or_else(|| {
                    t!(
                        "la lista ha cambiado: vuelve a buscar",
                        "the list has changed: reload it"
                    )
                    .to_owned()
                })
            })
            .collect()
    }
}

/// Un paquete tal como lo ve la ventana: el del motor más la versión anterior a la que se puede volver.
#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct PaqueteVentana<'a> {
    #[serde(flatten)]
    paquete: &'a Paquete,
    anterior: Option<AnteriorVentana>,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct AnteriorVentana {
    version: String,
    /// "20/12/2026 a las 22:15".
    fecha: String,
}

fn para_la_ventana(paquetes: &[Paquete], con_anteriores: bool) -> Value {
    let lista: Vec<PaqueteVentana> = paquetes
        .iter()
        .map(|p| PaqueteVentana {
            paquete: p,
            anterior: (con_anteriores && p.fuente() == Fuente::Winget)
                .then(|| versiones::anterior(p))
                .flatten()
                .map(|a| AnteriorVentana {
                    fecha: util::leer_iso(&a.date)
                        .map(|f| util::fecha_hora(f).replacen(' ', t!(" a las ", " at "), 1))
                        .unwrap_or_default(),
                    version: a.previous,
                }),
        })
        .collect();
    serde_json::to_value(lista).unwrap_or(Value::Null)
}

/// `WinGestor.Motor.exe --ventana <tubería>`.
pub fn servir(nombre: &str) -> i32 {
    let patron = Regex::new(r"^WinGestor\.Ventana\.[0-9a-f]{32}$").expect("patrón válido");
    if !patron.is_match(nombre) {
        return 2;
    }
    let Some(tuberia) = Tuberia::abrir(&format!(r"\\.\pipe\{nombre}"), 5000) else {
        return 3;
    };
    if !tuberia.servidor_es("WinGestor.exe") {
        registro::escribir(t!(
            "La tubería de la ventana no la atiende WinGestor.exe: no se usa",
            "The window's pipe is not served by WinGestor.exe: not used"
        ));
        return 4;
    }
    let sesion = Arc::new(Sesion {
        tuberia,
        escritura: Mutex::new(()),
        paquetes: Mutex::new(Vec::new()),
        abiertas: Mutex::new(Vec::new()),
        app: Mutex::new(None),
        ayudante: Mutex::new(EstadoAyudante::SinLanzar),
        activas: AtomicUsize::new(0),
    });
    sesion.enviar(&json!({"Tipo": "hola", "Version": PROTOCOLO, "App": util::VERSION}));

    sesion.tuberia.leer_lineas(|linea| {
        let Ok(orden) = serde_json::from_str::<Value>(linea) else {
            return;
        };
        let sesion = Arc::clone(&sesion);
        sesion.activas.fetch_add(1, Ordering::SeqCst);
        std::thread::spawn(move || {
            atender(&sesion, &orden);
            sesion.activas.fetch_sub(1, Ordering::SeqCst);
        });
    });

    // La ventana se ha cerrado: se termina lo que esté en marcha (una actualización a medias no se corta).
    while sesion.activas.load(Ordering::SeqCst) > 0 {
        std::thread::sleep(Duration::from_millis(500));
    }
    0
}

fn atender(sesion: &Arc<Sesion>, orden: &Value) {
    let n = orden["N"].clone();
    let progreso =
        |texto: &str| sesion.enviar(&json!({"N": n, "Tipo": "progreso", "Texto": texto}));
    let nombre = orden["Orden"].as_str().unwrap_or_default();
    let resultado = catch_unwind(AssertUnwindSafe(|| match nombre {
        "cargar" => cargar(sesion, &n),
        "revisar" => revisar(sesion, orden, &progreso),
        "abiertos" => buscar_abiertos(sesion, orden),
        "cerrar" => cerrar(sesion, orden),
        "forzar" => forzar(sesion, orden),
        "actualizar" => actualizar(sesion, orden, &progreso),
        "anterior" => volver_a_la_anterior(sesion, orden),
        "desinstalar" => desinstalar(sesion, orden),
        "buscar" => buscar(orden),
        "instalar" => instalar(orden),
        "ignorar" => ignorar(sesion, orden),
        "guardar-lista" => guardar_lista(sesion, orden),
        "leer-lista" => leer_lista(orden),
        "app-buscar" => app_buscar(sesion),
        "app-instalar" => app_instalar(sesion, &progreso),
        "probar-ia" => probar_ia(orden),
        "requisitos" => Ok(requisitos::atender(orden["Instalar"] == true, &|mut e| {
            e["N"] = n.clone();
            sesion.enviar(&e);
        })),
        _ => Err(tf!(
            "orden desconocida: {nombre}",
            "unknown command: {nombre}"
        )),
    }))
    .unwrap_or_else(|_| {
        Err(t!(
            "error inesperado en el motor de WinGestor",
            "unexpected error in the WinGestor engine"
        )
        .to_owned())
    });
    let mut fin = match resultado {
        Ok(Value::Object(datos)) => Value::Object(datos),
        Ok(_) => json!({}),
        Err(error) => json!({"Error": error}),
    };
    fin["N"] = n;
    fin["Tipo"] = json!("fin");
    sesion.enviar(&fin);
}

fn indices(orden: &Value, campo: &str) -> Vec<usize> {
    orden[campo]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_u64().map(|i| i as usize))
                .collect()
        })
        .unwrap_or_default()
}

fn indice(orden: &Value) -> Result<usize, String> {
    orden["Indice"]
        .as_u64()
        .map(|i| i as usize)
        .ok_or_else(|| t!("falta el paquete", "the package is missing").to_owned())
}

/// Todos los paquetes instalados, mostrando cada fuente en cuanto termina.
fn cargar(sesion: &Arc<Sesion>, n: &Value) -> Result<Value, String> {
    // Con el servicio de WinGestor no hace falta ningún aviso de UAC. Sin él, el único aviso, la primera vez que se
    // carga la lista: el ayudante con permisos para los programas de todo el equipo.
    if !servicio::disponible() {
        sesion.lanzar_ayudante();
    }
    let carga = catalogo::cargar_por_partes(&|paquetes, faltan| {
        sesion.enviar(&json!({
            "N": n,
            "Tipo": "lista",
            "Paquetes": para_la_ventana(&paquetes, false),
            "Faltan": faltan.iter().map(|f| f.rotulo()).collect::<Vec<_>>(),
        }));
    });
    let mut paquetes = carga.paquetes;
    // Veredictos de la IA ya guardados (los de la comprobación en segundo plano incluidos): no se vuelve a preguntar.
    ia::aplicar_guardados(&mut paquetes);
    sesion.enviar(&json!({
        "N": n,
        "Tipo": "lista",
        "Paquetes": para_la_ventana(&paquetes, true),
        "Faltan": [],
    }));
    *sesion.paquetes.lock().unwrap_or_else(|e| e.into_inner()) = paquetes;
    sesion
        .abiertas
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    Ok(json!({"Errores": carga.errores, "Ayudante": sesion.ayudante_listo()}))
}

/// Revisión con IA: los paquetes pedidos (aunque ya tengan veredicto y no sean versiones mayores) o, si no se pide
/// ninguno, los candidatos que aún no lo tienen.
fn revisar(sesion: &Arc<Sesion>, orden: &Value, progreso: &dyn Fn(&str)) -> Result<Value, String> {
    let mut ajustes: Ia = Ajustes::cargar().ai;
    let pedidos = indices(orden, "Indices");
    let elegidos = {
        let paquetes = sesion.paquetes.lock().unwrap_or_else(|e| e.into_inner());
        let validos: Vec<usize> = if pedidos.is_empty() {
            (0..paquetes.len())
                .filter(|&i| ia::es_candidata(&paquetes[i], ajustes.review_all))
                .collect()
        } else {
            pedidos
                .iter()
                .copied()
                .filter(|&i| paquetes.get(i).is_some_and(|p| ia::es_candidata(p, true)))
                .collect()
        };
        validos
            .into_iter()
            .map(|i| (i, paquetes[i].clone()))
            .collect::<Vec<_>>()
    };
    if !pedidos.is_empty() {
        ajustes.review_all = true; // Lo que has seleccionado se revisa aunque no sea una versión mayor.
    }
    let mut objetivos: Vec<Paquete> = elegidos.iter().map(|(_, p)| p.clone()).collect();
    let resultado = ia::revisar_con(
        &mut objetivos,
        &ajustes,
        progreso,
        &ia::Opciones {
            maximo: 100,
            presupuesto: Duration::from_secs(6 * 3600),
            forzar: !pedidos.is_empty(),
            guardar: true,
            ignorar_limite: true,
        },
        &|| false,
    );
    let mut veredictos = Vec::new();
    {
        let mut paquetes = sesion.paquetes.lock().unwrap_or_else(|e| e.into_inner());
        for ((i, antes), despues) in elegidos.iter().zip(&objetivos) {
            if let Some(p) = paquetes.get_mut(*i).filter(|p| p.clave() == antes.clave()) {
                p.veredicto = despues.veredicto;
                p.motivo_ia = despues.motivo_ia.clone();
            }
            veredictos.push(json!({
                "Indice": i,
                "Veredicto": despues.veredicto,
                "MotivoIa": despues.motivo_ia,
            }));
        }
    }
    Ok(json!({"Veredictos": veredictos, "Errores": resultado.errores}))
}

/// Programas (de winget o del registro) que están abiertos y no se pueden actualizar así. Con `Vinculados`, también
/// los que solo están abiertos porque otro programa usa sus archivos (se mira tras un fallo).
fn buscar_abiertos(sesion: &Arc<Sesion>, orden: &Value) -> Result<Value, String> {
    let vinculados = orden["Vinculados"].as_bool().unwrap_or(false);
    let elegidos: Vec<(usize, Paquete)> = sesion
        .elegir(&indices(orden, "Indices"))?
        .into_iter()
        .filter(|(_, p)| matches!(p.fuente(), Fuente::Winget | Fuente::Registro))
        .collect();
    let paquetes: Vec<Paquete> = elegidos.iter().map(|(_, p)| p.clone()).collect();
    let encontradas = abiertos::buscar(&paquetes, &|_| vinculados);
    let mut abiertas = sesion.abiertas.lock().unwrap_or_else(|e| e.into_inner());
    *abiertas = encontradas
        .into_iter()
        .map(|a| (elegidos[a.indice].0, a))
        .collect();
    Ok(json!({
        "Abiertas": abiertas.iter().enumerate().map(|(id, (indice, a))| json!({
            "Id": id,
            "Indice": indice,
            "Descripcion": a.descripcion(),
            "Vinculados": a.vinculados,
        })).collect::<Vec<_>>()
    }))
}

/// Cierra como con la X los programas abiertos indicados. Devuelve los que siguen abiertos con una ventana.
fn cerrar(sesion: &Arc<Sesion>, orden: &Value) -> Result<Value, String> {
    let ids = indices(orden, "Abiertas");
    let espera = Duration::from_secs(orden["Segundos"].as_u64().unwrap_or(15));
    let abiertas = sesion.abiertas.lock().unwrap_or_else(|e| e.into_inner());
    let elegidas: Vec<(usize, &Abierta)> = ids
        .iter()
        .filter_map(|&id| abiertas.get(id).map(|(_, a)| (id, a)))
        .collect();
    let referencias: Vec<&Abierta> = elegidas.iter().map(|(_, a)| *a).collect();
    let siguen = abiertos::cerrar_para_actualizar(&referencias, espera);
    Ok(json!({"Siguen": siguen.iter().map(|&i| elegidas[i].0).collect::<Vec<_>>()}))
}

fn forzar(sesion: &Arc<Sesion>, orden: &Value) -> Result<Value, String> {
    let ids = indices(orden, "Abiertas");
    let abiertas = sesion.abiertas.lock().unwrap_or_else(|e| e.into_inner());
    let elegidas: Vec<&Abierta> = ids
        .iter()
        .filter_map(|&id| abiertas.get(id).map(|(_, a)| a))
        .collect();
    abiertos::forzar(&elegidas);
    Ok(json!({}))
}

/// Cada fuente actualiza lo suyo en bloque. Después se vuelven a abrir los programas que se cerraron (`Reabrir`: ids
/// de la última búsqueda de programas abiertos).
fn actualizar(
    sesion: &Arc<Sesion>,
    orden: &Value,
    progreso: &dyn Fn(&str),
) -> Result<Value, String> {
    let mut objetivos: Vec<Paquete> = sesion
        .elegir(&indices(orden, "Indices"))?
        .into_iter()
        .map(|(_, p)| p)
        .filter(Paquete::aplicable)
        .collect();
    let reabrir: Vec<String> = {
        let abiertas = sesion.abiertas.lock().unwrap_or_else(|e| e.into_inner());
        indices(orden, "Reabrir")
            .into_iter()
            .filter_map(|id| abiertas.get(id))
            .flat_map(|(_, a)| a.reabrir.clone())
            .collect()
    };

    // Si la comprobación en segundo plano está actualizando, se espera a que termine.
    let bloqueo = Bloqueo::intentar().unwrap_or_else(|| {
        progreso(t!(
            "El agente en segundo plano está actualizando; se continuará en cuanto termine…",
            "The background agent is updating; this will continue as soon as it finishes…"
        ));
        Bloqueo::esperar()
    });
    let hay_de_equipo = objetivos
        .iter()
        .any(|p| p.fuente() == Fuente::Winget && p.equipo != Some(false));
    let (ayudante, motivo) = if hay_de_equipo && !servicio::disponible() {
        match sesion.ayudante(false) {
            Ok(a) => (Some(a), String::new()),
            Err(m) => (None, m),
        }
    } else {
        (
            None,
            t!(
                "no hay permisos de administrador",
                "there are no administrator permissions"
            )
            .to_owned(),
        )
    };
    let mut fallos = catalogo::actualizar(
        &mut objetivos,
        ayudante.as_deref().map(|a| a as &dyn Elevado),
        &motivo,
        progreso,
    );
    drop(bloqueo);

    for objetivo in &reabrir {
        if let Some(error) = abiertos::reabrir(objetivo) {
            fallos.push(error);
        }
    }
    Ok(json!({"Fallos": fallos}))
}

/// Vuelve a la versión que tenía un programa de winget antes de que WinGestor lo actualizara (últimos 30 días).
fn volver_a_la_anterior(sesion: &Arc<Sesion>, orden: &Value) -> Result<Value, String> {
    let (_, p) = sesion
        .elegir(&[indice(orden)?])?
        .pop()
        .ok_or(t!("falta el paquete", "the package is missing"))?;
    let anterior = versiones::anterior(&p).ok_or(t!(
        "ya no hay una versión anterior guardada",
        "there is no longer a previous version saved"
    ))?;
    let id = p.id.clone().unwrap_or_default();
    let origen = p.dato.clone().unwrap_or_default();
    let de_equipo = p.equipo != Some(false) && origen == "winget";
    if de_equipo {
        sesion
            .ayudante(true)
            .map_err(|m| {
                tf!(
                    "necesita permisos de administrador y {m}",
                    "administrator permission is needed and {m}"
                )
            })?
            .instalar_version(&id, &origen, &anterior.previous)?;
    } else {
        winget::instalar_version(&id, &origen, &anterior.previous)?;
    }
    versiones::olvidar(&id);
    versiones::retener(&id, &anterior.updated);
    registro::escribir(&tf!(
        "Vuelta atrás: {} {} → {}",
        "Rolled back: {} {} → {}",
        p.nombre,
        p.version.as_deref().unwrap_or_default(),
        anterior.previous
    ));
    Ok(json!({"Version": anterior.previous}))
}

fn desinstalar(sesion: &Arc<Sesion>, orden: &Value) -> Result<Value, String> {
    let (_, p) = sesion
        .elegir(&[indice(orden)?])?
        .pop()
        .ok_or(t!("falta el paquete", "the package is missing"))?;
    if !p.desinstalable {
        return Err(t!(
            "no se puede desinstalar desde WinGestor",
            "it cannot be uninstalled from WinGestor"
        )
        .to_owned());
    }
    match catalogo::desinstalar(&p) {
        Ok(()) => {
            registro::escribir(&tf!(
                "Desinstalado desde la ventana: {} {}",
                "Uninstalled from the window: {} {}",
                p.nombre,
                p.version.as_deref().unwrap_or_default()
            ));
            Ok(json!({}))
        }
        Err(e) if e == catalogo::CANCELADA => Ok(json!({"Cancelada": true})),
        Err(e) => Err(e),
    }
}

fn buscar(orden: &Value) -> Result<Value, String> {
    let texto = orden["Texto"].as_str().unwrap_or_default().trim();
    if texto.is_empty() || texto.chars().count() > 200 {
        return Err(t!("escribe qué buscar", "type what to search for").to_owned());
    }
    Ok(json!({"Resultados": winget::buscar(texto)?}))
}

fn instalar(orden: &Value) -> Result<Value, String> {
    let id = orden["Id"].as_str().unwrap_or_default();
    let origen = orden["Origen"].as_str().unwrap_or_default();
    if !ayudante::id_valido(id) || !matches!(origen, "winget" | "msstore") {
        return Err(t!("paquete no válido", "invalid package").to_owned());
    }
    winget::instalar(id, origen)?;
    registro::escribir(&tf!(
        "Instalado desde la ventana: {id} ({origen})",
        "Installed from the window: {id} ({origen})"
    ));
    Ok(json!({}))
}

/// Ignora la versión que hay (`"Como":"Version"`), todas (`"Siempre"`) o deja de ignorar (`null`).
fn ignorar(sesion: &Arc<Sesion>, orden: &Value) -> Result<Value, String> {
    let como: Option<Ignorada> = serde_json::from_value(orden["Como"].clone())
        .map_err(|e| tf!("orden no válida: {e}", "invalid command: {e}"))?;
    let pedidos = indices(orden, "Indices");
    let mut paquetes = sesion.paquetes.lock().unwrap_or_else(|e| e.into_inner());
    let mut elegidos: Vec<(usize, &mut Paquete)> = paquetes
        .iter_mut()
        .enumerate()
        .filter(|(i, _)| pedidos.contains(i))
        .collect();
    let mut suyos: Vec<&mut Paquete> = elegidos.iter_mut().map(|(_, p)| &mut **p).collect();
    ignoradas::cambiar(&mut suyos, como)?;
    let nombres: Vec<&str> = suyos.iter().map(|p| p.nombre.as_str()).collect();
    let nombres = nombres.join(", ");
    registro::escribir(&match como {
        Some(Ignorada::Version) => tf!(
            "Se ignora la versión disponible de: {nombres}",
            "Ignoring the available version of: {nombres}"
        ),
        Some(Ignorada::Siempre) => tf!(
            "Se ignoran todas las actualizaciones de: {nombres}",
            "Ignoring all updates of: {nombres}"
        ),
        None => tf!(
            "Se dejan de ignorar las actualizaciones de: {nombres}",
            "No longer ignoring updates of: {nombres}"
        ),
    });
    Ok(json!({"Ignoradas": elegidos.iter().map(|(i, p)| json!({
        "Indice": i,
        "Ignorada": p.ignorada,
    })).collect::<Vec<_>>()}))
}

fn ruta(orden: &Value) -> Result<&std::path::Path, String> {
    orden["Ruta"]
        .as_str()
        .map(std::path::Path::new)
        .filter(|r| r.is_absolute())
        .ok_or_else(|| t!("falta el archivo", "the file is missing").to_owned())
}

/// Los programas de winget de la última lista, en un archivo para otro equipo.
fn guardar_lista(sesion: &Arc<Sesion>, orden: &Value) -> Result<Value, String> {
    let paquetes = sesion.paquetes.lock().unwrap_or_else(|e| e.into_inner());
    Ok(json!({"Programas": lista::guardar(ruta(orden)?, &paquetes)?}))
}

fn leer_lista(orden: &Value) -> Result<Value, String> {
    let (programas, fuera) = lista::leer(ruta(orden)?)?;
    Ok(json!({"Resultados": programas, "Fuera": fuera}))
}

fn app_buscar(sesion: &Arc<Sesion>) -> Result<Value, String> {
    let nueva = app::buscar();
    let version = nueva.as_ref().map(|v| v.version.clone());
    *sesion.app.lock().unwrap_or_else(|e| e.into_inner()) = nueva;
    Ok(json!({"Version": version}))
}

/// Instala la versión nueva de WinGestor. La ventana debe cerrarse justo después: el MSI la vuelve a abrir.
fn app_instalar(sesion: &Arc<Sesion>, progreso: &dyn Fn(&str)) -> Result<Value, String> {
    let version = sesion
        .app
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or(t!(
            "no hay ninguna versión nueva",
            "there is no new version"
        ))?;
    app::instalar(&version, true, progreso)?;
    Ok(json!({}))
}

/// Prueba de conexión con los ajustes del formulario (aún sin guardar).
fn probar_ia(orden: &Value) -> Result<Value, String> {
    let ajustes: Ia = serde_json::from_value(orden["Ajustes"].clone())
        .map_err(|e| tf!("ajustes no válidos: {e}", "invalid settings: {e}"))?;
    Ok(json!({"Texto": ia::probar(&ajustes)?}))
}

/// `--probar-ventana salida.json`: la lista completa tal como se manda a la ventana (no cambia nada).
pub fn probar(salida: &str) -> i32 {
    let mut carga = catalogo::cargar_todo();
    ia::aplicar_guardados(&mut carga.paquetes);
    let texto =
        serde_json::to_string_pretty(&para_la_ventana(&carga.paquetes, true)).unwrap_or_default();
    i32::from(std::fs::write(salida, texto).is_err())
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn paquetes_como_los_lee_la_ventana() {
        let p = Paquete {
            nombre: "Git".into(),
            id: Some("Git.Git".into()),
            version: Some("2.40".into()),
            disponible: Some("2.41".into()),
            fuente: Some(Fuente::Winget),
            actualizable: true,
            vulnerabilidades: vec!["CVE-1".into()],
            ..Default::default()
        };
        let v = para_la_ventana(&[p], false);
        let p = &v[0];
        for campo in [
            "Nombre",
            "Id",
            "Version",
            "Disponible",
            "DestinoPropio",
            "Editor",
            "TamanoKb",
            "Carpeta",
            "Equipo",
            "Fuente",
            "Dato",
            "Desinstalable",
            "Actualizable",
            "Seguridad",
            "Nota",
            "Veredicto",
            "MotivoIa",
            "Vulnerabilidades",
            "Ignorada",
            "Anterior",
        ] {
            assert!(p.get(campo).is_some(), "falta {campo}");
        }
        assert_eq!(p["Fuente"], "Winget");
        assert_eq!(p["Seguridad"], "Segura");
    }

    #[test]
    fn rechaza_tuberias_ajenas() {
        assert_eq!(servir("WinGestor.Agente.1"), 2);
        assert_eq!(servir(r"..\otra"), 2);
    }
}
