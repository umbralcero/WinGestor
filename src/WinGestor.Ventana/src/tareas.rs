//! Lo que hacen los botones: cada tarea va en su hilo, le pide cosas al motor, pregunta en la ventana y espera la
//! respuesta. Hablan con el resto por un [`Puente`]: así se prueban sin motor ni ventana.

use std::collections::HashSet;

use serde_json::{Value, json};

use crate::modelo::{Encontrado, Paquete};
use crate::motor::Motor;
use crate::recado::{Envio, Pregunta, Recado, Respuesta, Veredicto};
use crate::{archivos, registro};

pub const INSTALADOS: usize = 0;
pub const BUSCAR: usize = 1;

pub trait Puente {
    /// Pide algo al motor y espera a que termine.
    fn pedir(&self, orden: &str, datos: Value, evento: &mut dyn FnMut(&Value)) -> Result<Value, String>;
    fn preguntar(&self, p: Pregunta) -> Respuesta;
    /// Pide un archivo de lista: dónde guardarla o cuál abrir (`None`: se ha cancelado).
    fn archivo(&self, guardar: bool) -> Result<Option<String>, String>;
    fn recado(&self, r: Recado);
}

/// El puente de verdad: el motor compartido y la ventana.
pub struct Conexion(pub Envio);

impl Puente for Conexion {
    fn pedir(&self, orden: &str, datos: Value, evento: &mut dyn FnMut(&Value)) -> Result<Value, String> {
        Motor::compartido()?.pedir(orden, datos, evento)
    }

    fn preguntar(&self, p: Pregunta) -> Respuesta {
        self.0.preguntar(p)
    }

    fn archivo(&self, guardar: bool) -> Result<Option<String>, String> {
        archivos::elegir_lista(self.0.ventana(), guardar).map_err(|e| e.message())
    }

    fn recado(&self, r: Recado) {
        self.0.mandar(r);
    }
}

/// Lanza una tarea de una pestaña en su hilo. Pase lo que pase, al acabar la pestaña queda libre.
pub fn lanzar(envio: Envio, pestana: usize, paquetes: Vec<Paquete>, f: impl FnOnce(&mut Tareas) + Send + 'static) {
    struct Libera(Envio, usize);
    impl Drop for Libera {
        fn drop(&mut self) {
            self.0.mandar(Recado::Libre(self.1));
        }
    }
    std::thread::spawn(move || {
        let _libera = Libera(envio.clone(), pestana);
        f(&mut Tareas {
            puente: &Conexion(envio),
            paquetes,
        });
    });
}

pub struct Tareas<'a> {
    pub puente: &'a dyn Puente,
    /// La última lista del motor.
    pub paquetes: Vec<Paquete>,
}

/// Un programa abierto que impide actualizar.
#[derive(Clone)]
struct Abierto {
    /// Su número en la última búsqueda del motor.
    id: u64,
    indice: usize,
    descripcion: String,
    /// Lo está porque otros programas usan sus archivos.
    vinculado: bool,
}

fn textos(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t.as_str().map(str::to_owned))
        .collect()
}

fn numeros(v: &Value) -> Vec<u64> {
    v.as_array().into_iter().flatten().filter_map(Value::as_u64).collect()
}

fn vinetas<T>(lista: &[T], texto: impl Fn(&T) -> String) -> String {
    let lineas: Vec<String> = lista.iter().map(|t| format!("  • {}", texto(t))).collect();
    lineas.join("\n")
}

fn descripciones(abiertos: &[Abierto]) -> String {
    let d: Vec<&str> = abiertos.iter().map(|a| a.descripcion.as_str()).collect();
    d.join(", ")
}

/// Un fallo del motor empieza por el nombre del paquete.
fn es_de(fallo: &str, p: &Paquete) -> bool {
    fallo.strip_prefix(&p.nombre).is_some_and(|r| r.starts_with(' '))
}

impl Tareas<'_> {
    fn estado(&self, texto: impl Into<String>) {
        self.puente.recado(Recado::Estado(INSTALADOS, texto.into()));
    }

    fn pedir(&self, orden: &str, datos: Value) -> Result<Value, String> {
        self.puente.pedir(orden, datos, &mut |e| {
            if let Some(t) = e["Texto"].as_str() {
                self.estado(t);
            }
        })
    }

    fn confirmar(&self, titulo: &str, texto: String, accion: &str) -> bool {
        self.puente.preguntar(Pregunta {
            titulo: titulo.into(),
            texto,
            principal: Some(accion.into()),
            secundaria: None,
            cerrar: t!("Cancelar", "Cancel").into(),
        }) == Respuesta::Principal
    }

    fn estos(&self, indices: &[usize]) -> Vec<Paquete> {
        indices.iter().filter_map(|i| self.paquetes.get(*i)).cloned().collect()
    }

    // ───────────────────────────── La lista ─────────────────────────────

    pub fn cargar(&mut self) {
        self.estado(t!(
            "Buscando programas y módulos instalados y comprobando actualizaciones…",
            "Looking for installed programs and modules and checking for updates…"
        ));
        let puente = self.puente;
        let mut paquetes: Vec<Paquete> = Vec::new();
        // El motor manda la lista cada vez que termina una fuente, sin esperar a la más lenta (pip).
        let r = puente.pedir("cargar", json!({}), &mut |e| {
            if e["Tipo"] != "lista" {
                return;
            }
            paquetes = serde_json::from_value(e["Paquetes"].clone()).unwrap_or_default();
            for (i, p) in paquetes.iter_mut().enumerate() {
                p.indice = i;
            }
            puente.recado(Recado::Paquetes(paquetes.clone()));
            let faltan = textos(&e["Faltan"]);
            if !faltan.is_empty() {
                let hasta = if paquetes.is_empty() {
                    t!("Cargando…", "Loading…").to_owned()
                } else {
                    tf!("Cargando… {} elementos hasta ahora", "Loading… {} items so far", paquetes.len())
                };
                let texto = tf!("{hasta} · falta: {}", "{hasta} · remaining: {}", faltan.join(", "));
                puente.recado(Recado::Estado(INSTALADOS, texto));
            }
        });
        self.paquetes = paquetes;
        let errores = match r {
            Ok(fin) => {
                puente.recado(Recado::Ayudante(fin["Ayudante"].as_bool().unwrap_or(false)));
                textos(&fin["Errores"])
            }
            Err(e) => vec![e],
        };
        puente.recado(Recado::Contar(if errores.is_empty() {
            String::new()
        } else {
            tf!("  ·  Errores: {}", "  ·  Errors: {}", errores.join("; "))
        }));
    }

    // ───────────────────────────── Revisión con IA ─────────────────────────────

    /// Revisa las elegidas (aunque ya tengan veredicto) o, si no hay ninguna, las que aún no lo tienen. `todas`: no
    /// solo las versiones mayores.
    pub fn revisar(&mut self, elegidas: &[usize], todas: bool) {
        let elegidas: Vec<usize> = elegidas
            .iter()
            .copied()
            .filter(|i| self.paquetes.get(*i).is_some_and(Paquete::aplicable))
            .collect();
        let mirar: Vec<usize> = if elegidas.is_empty() {
            (0..self.paquetes.len())
                .filter(|i| self.paquetes[*i].aplicable() && (todas || self.paquetes[*i].mayor()))
                .collect()
        } else {
            elegidas.clone()
        };

        let errores = match self.pedir("revisar", json!({ "Indices": elegidas })) {
            Ok(fin) => {
                let mut nuevos = Vec::new();
                for v in fin["Veredictos"].as_array().into_iter().flatten() {
                    let texto = |clave: &str| v[clave].as_str().map(str::to_owned);
                    let Some(p) = v["Indice"]
                        .as_u64()
                        .and_then(|i| self.paquetes.get_mut(i as usize))
                    else {
                        continue;
                    };
                    p.veredicto = texto("Veredicto");
                    p.motivo_ia = texto("MotivoIa");
                    nuevos.push(Veredicto {
                        indice: p.indice,
                        veredicto: p.veredicto.clone(),
                        motivo: p.motivo_ia.clone(),
                    });
                }
                self.puente.recado(Recado::Veredictos(nuevos));
                textos(&fin["Errores"])
            }
            Err(e) => vec![e],
        };

        let mirados = self.estos(&mirar);
        let con = |veredicto: &str| -> Vec<Paquete> {
            mirados
                .iter()
                .filter(|p| p.veredicto.as_deref() == Some(veredicto))
                .cloned()
                .collect()
        };
        let seguras = con("Segura");
        self.puente.recado(Recado::Contar(tf!(
            "  ·  IA: {} de {} actualizaciones parecen seguras", "  ·  AI: {} of {} updates look safe",
            seguras.len(),
            mirados.len()
        )));

        let mut partes: Vec<String> = [
            ("Segura", t!("✅ Seguras", "✅ Safe")),
            ("Revisar", t!("🔍 Para revisar (no se aplican solas)", "🔍 To review (not applied automatically)")),
            ("No", t!("⛔ No actualizar", "⛔ Do not update")),
        ]
        .into_iter()
        .map(|(v, titulo)| (titulo, con(v)))
        .filter(|(_, lista)| !lista.is_empty())
        .map(|(titulo, lista)| {
            let lineas = vinetas(&lista, |p| {
                format!(
                    "{} {} → {}  [{}]\n      {}",
                    p.nombre,
                    p.version.as_deref().unwrap_or_default(),
                    p.destino(),
                    p.editor.as_deref().unwrap_or_default(),
                    p.motivo_ia.as_deref().unwrap_or_default()
                )
            });
            format!("{titulo} ({}):\n{lineas}", lista.len())
        })
        .collect();
        if !errores.is_empty() {
            partes.push(tf!(
                "No se han podido revisar:\n{}", "Could not be reviewed:\n{}",
                vinetas(&errores, String::clone)
            ));
        }
        if partes.is_empty() {
            partes.push(t!(
                "No hay actualizaciones pendientes de revisar.",
                "There are no updates waiting for review."
            ).into());
        }

        let respuesta = self.puente.preguntar(Pregunta {
            titulo: t!("Revisión con IA", "AI review").into(),
            texto: partes.join("\n\n"),
            principal: (!seguras.is_empty()).then(|| tf!(
                "Actualizar las {} seguras",
                "Update the safe ones ({})",
                seguras.len()
            )),
            secundaria: None,
            cerrar: t!("Cerrar", "Close").into(),
        });
        if respuesta == Respuesta::Principal {
            self.preparar(seguras);
        }
    }

    // ───────────────────────────── Actualizar ─────────────────────────────

    /// Las elegidas o, con `None`, todo lo que se puede aplicar (las bloqueadas se explican).
    pub fn actualizar(&mut self, elegidas: Option<&[usize]>) {
        let (titulo, lista) = match elegidas {
            Some(i) => (t!("Actualizar selección", "Update selected"), self.estos(i)),
            None => (t!("Actualizar todo", "Update all"), self.paquetes.clone()),
        };
        let (aplicables, bloqueadas): (Vec<_>, Vec<_>) = lista
            .into_iter()
            .filter(Paquete::hay_actualizacion)
            .partition(Paquete::aplicable);
        if self.confirmar(titulo, resumen(&aplicables, &bloqueadas), t!("Actualizar", "Update")) {
            self.preparar(aplicables);
        }
    }

    fn abiertos(&self, paquetes: &[Paquete], vinculados: bool) -> Result<Vec<Abierto>, String> {
        let indices: Vec<usize> = paquetes.iter().map(|p| p.indice).collect();
        let fin = self.pedir("abiertos", json!({"Indices": indices, "Vinculados": vinculados}))?;
        Ok(fin["Abiertas"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                Some(Abierto {
                    id: a["Id"].as_u64()?,
                    indice: a["Indice"].as_u64()? as usize,
                    descripcion: a["Descripcion"].as_str().unwrap_or_default().into(),
                    vinculado: !textos(&a["Vinculados"]).is_empty(),
                })
            })
            .collect())
    }

    /// Los cierra como con la X (15 s, más el tiempo de contestar si preguntan). Devuelve los que siguen abiertos.
    fn cerrar(&self, abiertos: &[Abierto]) -> Result<Vec<Abierto>, String> {
        self.estado(tf!("Cerrando {}…", "Closing {}…", descripciones(abiertos)));
        let ids: Vec<u64> = abiertos.iter().map(|a| a.id).collect();
        let fin = self.pedir("cerrar", json!({"Abiertas": ids, "Segundos": 15}))?;
        let siguen = numeros(&fin["Siguen"]);
        Ok(abiertos.iter().filter(|a| siguen.contains(&a.id)).cloned().collect())
    }

    /// Los instaladores fallan si el programa está abierto: antes de actualizar se ofrece cerrar los que lo estén (y
    /// volver a abrirlos al terminar), omitirlos o cancelar.
    fn preparar(&mut self, mut paquetes: Vec<Paquete>) {
        self.estado(t!("Comprobando si hay programas abiertos…", "Checking for open programs…"));
        let programas: Vec<Paquete> = paquetes.iter().filter(|p| p.es_programa()).cloned().collect();
        // Los que solo usan archivos de otro (vinculados) se miran después, si su actualización falla.
        let abiertos = match self.abiertos(&programas, false) {
            Ok(a) => a,
            Err(e) => {
                self.estado(tf!(
                    "No se pudo comprobar qué programas están abiertos: {e}",
                    "Could not check which programs are open: {e}"
                ));
                return;
            }
        };
        let mut reabrir = Vec::new();
        if !abiertos.is_empty() {
            let respuesta = self.puente.preguntar(Pregunta {
                titulo: t!("Programas abiertos", "Open programs").into(),
                texto: tf!(
                    "Estos programas están abiertos (o hay otros usando sus archivos) y no se pueden actualizar \
                     así:\n{}\n\n«Cerrar y actualizar» los cierra como si pulsaras la X (te avisarán si hay algo sin \
                     guardar) y los vuelve a abrir al terminar.",
                    "These programs are open (or others are using their files) and cannot be updated like \
                     this:\n{}\n\n“Close and update” closes them as if you clicked the X (they will warn you about \
                     anything unsaved) and opens them again when it finishes.",
                    vinetas(&abiertos, |a| a.descripcion.clone())
                ),
                principal: Some(t!("Cerrar y actualizar", "Close and update").into()),
                secundaria: Some(t!("Omitirlos", "Skip them").into()),
                cerrar: t!("Cancelar", "Cancel").into(),
            });
            match respuesta {
                Respuesta::Cerrar => {
                    self.puente.recado(Recado::Contar(String::new()));
                    return;
                }
                Respuesta::Secundaria => omitir(&mut paquetes, &abiertos),
                Respuesta::Principal => {
                    let siguen = match self.cerrar(&abiertos) {
                        Ok(s) => s,
                        Err(e) => {
                            self.estado(tf!(
                                "No se pudieron cerrar los programas: {e}",
                                "Could not close the programs: {e}"
                            ));
                            return;
                        }
                    };
                    if !siguen.is_empty() && !self.forzar(&siguen) {
                        omitir(&mut paquetes, &siguen);
                    }
                    reabrir = abiertos
                        .iter()
                        .filter(|a| paquetes.iter().any(|p| p.indice == a.indice))
                        .map(|a| a.id)
                        .collect();
                }
            }
        }
        if paquetes.is_empty() {
            self.estado(t!("No se ha actualizado nada.", "Nothing was updated."));
            return;
        }
        self.aplicar(paquetes, reabrir, true);
    }

    fn forzar(&self, siguen: &[Abierto]) -> bool {
        let respuesta = self.puente.preguntar(Pregunta {
            titulo: t!("No se han cerrado", "They did not close").into(),
            texto: tf!(
                "Estos programas siguen abiertos con una ventana (quizá esperan una respuesta):\n{}\n\n¿Forzar el \
                 cierre? Se perdería lo que no esté guardado en ellos.",
                "These programs still have a window open (they may be waiting for an answer):\n{}\n\nForce them to \
                 close? Anything unsaved in them would be lost.",
                vinetas(siguen, |a| a.descripcion.clone())
            ),
            principal: Some(t!("Forzar cierre", "Force close").into()),
            secundaria: None,
            cerrar: t!("Omitirlos", "Skip them").into(),
        });
        let ids: Vec<u64> = siguen.iter().map(|a| a.id).collect();
        respuesta == Respuesta::Principal && self.pedir("forzar", json!({ "Abiertas": ids })).is_ok()
    }

    /// `reabrir`: los programas que se cerraron y se vuelven a abrir al final. `reintentar`: si falla un programa
    /// porque otros usan sus archivos, ofrecer cerrarlos y probar otra vez.
    fn aplicar(&mut self, paquetes: Vec<Paquete>, reabrir: Vec<u64>, reintentar: bool) {
        let indices: Vec<usize> = paquetes.iter().map(|p| p.indice).collect();
        // Si el agente está actualizando, el motor espera a que termine (y lo dice).
        let fallos = match self.pedir("actualizar", json!({"Indices": indices, "Reabrir": reabrir})) {
            Ok(fin) => textos(&fin["Fallos"]),
            Err(e) => vec![tf!("No se pudo actualizar: {e}", "Could not update: {e}")],
        };
        if reintentar && self.reintentar(&paquetes, &fallos) {
            return;
        }
        self.cargar();
        if !fallos.is_empty() {
            self.puente.recado(Recado::Sumar(tf!(
                "  ·  Fallaron {} (detalles en la ventana)", "  ·  {} failed (details in the window)",
                fallos.len()
            )));
            self.contar_fallos(&fallos);
        }
    }

    fn contar_fallos(&self, fallos: &[String]) {
        let lineas: Vec<String> = fallos.iter().map(|f| format!("• {f}")).collect();
        self.puente.preguntar(Pregunta::aviso(
            t!("Algunas actualizaciones no se han podido aplicar", "Some updates could not be applied"),
            &lineas.join("\n\n"),
        ));
    }

    /// Programas que han fallado porque otros tienen abiertos sus archivos (OBS con la cámara virtual en Slack): se
    /// ofrece cerrarlos, reintentar y volver a abrirlos. Devuelve true si se ha reintentado (ya cuenta sus fallos).
    fn reintentar(&mut self, paquetes: &[Paquete], fallos: &[String]) -> bool {
        let fallidos: Vec<Paquete> = paquetes
            .iter()
            .filter(|p| p.es_programa() && fallos.iter().any(|f| es_de(f, p)))
            .cloned()
            .collect();
        if fallidos.is_empty() {
            return false;
        }
        let mut abiertos = self.abiertos(&fallidos, true).unwrap_or_default();
        abiertos.retain(|a| a.vinculado);
        if abiertos.is_empty() {
            return false;
        }
        let respuesta = self.puente.preguntar(Pregunta {
            titulo: t!("Otros programas usan sus archivos", "Other programs are using their files").into(),
            texto: tf!(
                "No se ha podido actualizar porque otros programas tienen abiertos sus archivos:\n{}\n\n«Cerrar y \
                 reintentar» los cierra como si pulsaras la X (te avisarán si hay algo sin guardar), vuelve a \
                 intentar la actualización y los abre de nuevo al terminar.",
                "Could not update because other programs have their files open:\n{}\n\n“Close and retry” closes them \
                 as if you clicked the X (they will warn you about anything unsaved), tries the update again and \
                 opens them when it finishes.",
                vinetas(&abiertos, |a| a.descripcion.clone())
            ),
            principal: Some(t!("Cerrar y reintentar", "Close and retry").into()),
            secundaria: None,
            cerrar: t!("Ahora no", "Not now").into(),
        });
        if respuesta != Respuesta::Principal {
            return false;
        }
        let Ok(siguen) = self.cerrar(&abiertos) else {
            return false;
        };
        abiertos.retain(|a| siguen.iter().all(|s| s.id != a.id));
        if abiertos.is_empty() {
            return false;
        }
        let otra_vez: Vec<Paquete> = fallidos
            .into_iter()
            .filter(|p| abiertos.iter().any(|a| a.indice == p.indice))
            .collect();
        let resto: Vec<String> = fallos
            .iter()
            .filter(|f| !otra_vez.iter().any(|p| es_de(f, p)))
            .cloned()
            .collect();
        self.aplicar(otra_vez, abiertos.iter().map(|a| a.id).collect(), false);
        if !resto.is_empty() {
            self.contar_fallos(&resto);
        }
        true
    }

    // ───────────────────────────── Un solo programa ─────────────────────────────

    /// Vuelve a la versión que tenía antes de que WinGestor lo actualizara (30 días).
    pub fn anterior(&mut self, indice: usize, ayudante: bool) {
        let Some(p) = self.paquetes.get(indice).cloned() else {
            return;
        };
        let Some(anterior) = &p.anterior else { return };
        let de_todo_el_equipo = p.equipo != Some(false) && p.dato.as_deref() == Some("winget");
        let texto = tf!(
            "¿Volver a instalar {} {}? Ahora tienes la {} (actualizada el {}).\n\nCierra el programa antes. WinGestor \
             la seguirá proponiendo como actualización, pero no la aplicará sola mientras sea esta misma versión.{}",
            "Go back to {} {}? You now have {} (updated on {}).\n\nClose the program first. WinGestor will keep \
             suggesting the update, but will not apply it automatically while it is this same version.{}",
            p.nombre,
            anterior.version,
            p.version.as_deref().unwrap_or_default(),
            anterior.fecha,
            if de_todo_el_equipo && !ayudante {
                t!(
                    "\n\nEstá instalado para todo el equipo: Windows te pedirá permiso de administrador.",
                    "\n\nIt is installed for all users: Windows will ask for administrator permission."
                )
            } else {
                ""
            }
        );
        if !self.confirmar(t!(
            "Volver a la versión anterior",
            "Go back to the previous version"
        ), texto, t!("Volver a la anterior", "Go back")) {
            return;
        }
        self.estado(tf!("Instalando {} {}…", "Installing {} {}…", p.nombre, anterior.version));
        match self.pedir("anterior", json!({ "Indice": indice })) {
            Ok(_) => {
                self.cargar();
                self.estado(tf!(
                    "{} ha vuelto a la versión {}.",
                    "{} is back to version {}.",
                    p.nombre, anterior.version
                ));
            }
            Err(e) => self.estado(tf!(
                "No se pudo volver a {} {}: {e}",
                "Could not go back to {} {}: {e}",
                p.nombre, anterior.version
            )),
        }
    }

    pub fn desinstalar(&mut self, indice: usize) {
        let Some(p) = self.paquetes.get(indice).cloned() else {
            return;
        };
        let texto = tf!(
            "¿Desinstalar «{}»?\n\nOrigen: {}",
            "Uninstall “{}”?\n\nSource: {}",
            p.nombre, p.nombre_fuente()
        );
        if !self.confirmar(t!("Desinstalar", "Uninstall"), texto, t!("Desinstalar", "Uninstall")) {
            return;
        }
        self.estado(tf!("Desinstalando {}…", "Uninstalling {}…", p.nombre));
        match self.pedir("desinstalar", json!({ "Indice": indice })) {
            // Se ha rechazado el aviso de permisos del desinstalador.
            Ok(fin) if fin["Cancelada"] == true => self.estado(t!("Desinstalación cancelada.", "Uninstall canceled.")),
            Ok(_) => self.cargar(),
            Err(e) => self.estado(tf!("Error al desinstalar {}: {e}", "Error uninstalling {}: {e}", p.nombre)),
        }
    }

    // ───────────────────────────── Ignorar ─────────────────────────────

    /// No proponer más la versión que hay (o ninguna) de los elegidos, o volver a proponerlas.
    pub fn ignorar(&self, indices: &[usize], ignorar: bool) {
        let mut elegidos = self.estos(indices);
        elegidos.retain(Paquete::ignorable);
        let como = if ignorar {
            // Saltarse «esta versión» solo tiene sentido si todos tienen una.
            let con_version = elegidos.iter().all(|p| p.disponible.is_some());
            let nombres = vinetas(&elegidos[..elegidos.len().min(12)], |p| {
                match p.disponible {
                    Some(_) => format!("{} {}", p.nombre, p.destino()),
                    None => p.nombre.clone(),
                }
            });
            let mas = match elegidos.len() {
                n if n > 12 => tf!("\n  • … y {} más", "\n  • … and {} more", n - 12),
                _ => String::new(),
            };
            let corrige = if elegidos.iter().any(|p| !p.vulnerabilidades.is_empty()) {
                t!(
                    "\n\n🛡️ Alguna corrige vulnerabilidades conocidas: si la ignoras, seguirás expuesto a ellas.",
                    "\n\n🛡️ Some fix known vulnerabilities: if you ignore them, you will still be exposed."
                )
            } else {
                ""
            };
            let siempre = t!("Todas", "All versions").to_owned();
            let respuesta = self.puente.preguntar(Pregunta {
                titulo: t!("Ignorar actualizaciones", "Ignore updates").into(),
                texto: tf!(
                    "{nombres}{mas}\n\nWinGestor no las propondrá ni las aplicará, tampoco en segundo plano. Seguirán en \
                     la lista con el estado 🔕, y ahí puedes dejar de ignorarlas.{corrige}",
                    "{nombres}{mas}\n\nWinGestor will not suggest or apply them, not even in the background. They stay in \
                     the list with the 🔕 status, where you can stop ignoring them.{corrige}"
                ),
                principal: Some(if con_version {
                    t!("Solo esta versión", "Only this version").into()
                } else {
                    siempre.clone()
                }),
                secundaria: con_version.then_some(siempre),
                cerrar: t!("Cancelar", "Cancel").into(),
            });
            match respuesta {
                Respuesta::Cerrar => return,
                Respuesta::Principal if con_version => json!("Version"),
                _ => json!("Siempre"),
            }
        } else {
            Value::Null
        };
        let indices: Vec<usize> = elegidos.iter().map(|p| p.indice).collect();
        match self.pedir("ignorar", json!({"Indices": indices, "Como": como})) {
            Ok(fin) => self.puente.recado(Recado::Ignoradas(
                fin["Ignoradas"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|i| Some((i["Indice"].as_u64()? as usize, i["Ignorada"].as_str().map(Into::into))))
                    .collect(),
            )),
            Err(e) => self.estado(tf!("No se pudo cambiar: {e}", "Could not change it: {e}")),
        }
    }

    // ───────────────────────────── Buscar e instalar ─────────────────────────────

    fn estado_buscar(&self, texto: impl Into<String>) {
        self.puente.recado(Recado::Estado(BUSCAR, texto.into()));
    }

    pub fn buscar(&self, texto: &str) {
        self.estado_buscar(tf!("Buscando «{texto}»…", "Searching for “{texto}”…"));
        match self.puente.pedir("buscar", json!({ "Texto": texto }), &mut |_| {}) {
            Ok(fin) => {
                let r: Vec<Encontrado> = serde_json::from_value(fin["Resultados"].clone()).unwrap_or_default();
                self.estado_buscar(match r.len() {
                    0 => t!("No se ha encontrado nada.", "Nothing found.").into(),
                    100 => {
                        t!(
                            "Se muestran los 100 primeros resultados: afina la búsqueda si no ves lo que buscas.",
                            "Showing the first 100 results: refine your search if you do not see what you are looking \
                             for."
                        ).to_owned()
                    }
                    n => tf!("{n} resultados.", "{n} results."),
                });
                self.puente.recado(Recado::Resultados(r));
            }
            Err(e) => self.estado_buscar(tf!("Error al buscar: {e}", "Search error: {e}")),
        }
    }

    pub fn instalar(&self, p: &Encontrado) {
        let origen = p.source.as_deref().unwrap_or_default();
        let texto = tf!(
            "¿Instalar «{}» {}?\n\nId: {}\nOrigen: {origen}\n\nComprueba que el Id corresponde al fabricante que \
             esperas: en los repositorios hay paquetes con nombres parecidos.",
            "Install “{}” {}?\n\nID: {}\nSource: {origen}\n\nCheck that the ID belongs to the publisher you expect: \
             repositories contain packages with similar names.",
            p.name,
            p.version.as_deref().unwrap_or_default(),
            p.id
        );
        if !self.confirmar(t!("Instalar", "Install"), texto, t!("Instalar", "Install")) {
            return;
        }
        self.estado_buscar(tf!(
            "Instalando {}… (puede aparecer un aviso de Windows pidiendo permisos)",
            "Installing {}… (Windows may ask for permission)",
            p.name
        ));
        let datos = json!({"Id": p.id, "Origen": p.source});
        match self.puente.pedir("instalar", datos, &mut |_| {}) {
            Ok(_) => {
                self.estado_buscar(tf!("{} se ha instalado correctamente.", "{} was installed successfully.", p.name));
                self.puente.recado(Recado::Instalado(p.id.clone()));
            }
            Err(e) => self.estado_buscar(tf!("Error al instalar {}: {e}", "Error installing {}: {e}", p.name)),
        }
    }

    /// Instala varios, uno detrás de otro; si uno falla se sigue con los demás.
    pub fn instalar_varios(&self, programas: &[Encontrado]) {
        let total = programas.len();
        let mut lista = vinetas(&programas[..total.min(15)], |p| {
            // Las listas de `winget export` no traen nombres.
            if p.name == p.id { p.id.clone() } else { format!("{} ({})", p.name, p.id) }
        });
        if total > 15 {
            lista += &tf!("\n  • … y {} más", "\n  • … and {} more", total - 15);
        }
        let texto = tf!(
            "¿Instalar estos {total} programas?\n\n{lista}\n\nComprueba los Id si la lista no es tuya. Windows puede \
             pedirte permiso en algunos.",
            "Install these {total} programs?\n\n{lista}\n\nCheck the IDs if the list is not yours. Windows may ask for \
             permission for some of them."
        );
        if !self.confirmar(t!("Instalar", "Install"), texto, t!("Instalar", "Install")) {
            return;
        }
        let mut instalados = Vec::new();
        let mut fallos = Vec::new();
        for (n, p) in programas.iter().enumerate() {
            self.estado_buscar(tf!("Instalando {}/{total}: {}…", "Installing {}/{total}: {}…", n + 1, p.name));
            match self.puente.pedir("instalar", json!({"Id": p.id, "Origen": p.source}), &mut |_| {}) {
                Ok(_) => instalados.push(p.id.clone()),
                Err(e) => fallos.push(format!("{} ({e})", p.name)),
            }
        }
        self.estado_buscar(if fallos.is_empty() {
            tf!("Se han instalado los {total} programas.", "All {total} programs were installed.")
        } else {
            tf!(
                "Instalados {} de {total}. Han fallado {}.",
                "Installed {} of {total}. {} failed.",
                instalados.len(),
                fallos.len()
            )
        });
        for id in instalados {
            self.puente.recado(Recado::Instalado(id));
        }
        if !fallos.is_empty() {
            let lineas: Vec<String> = fallos.iter().map(|f| format!("• {f}")).collect();
            self.puente.preguntar(Pregunta::aviso(
                t!("Algunos programas no se han podido instalar", "Some programs could not be installed"),
                &lineas.join("\n\n"),
            ));
        }
    }

    // ───────────────────────────── Listas de programas ─────────────────────────────

    pub fn guardar_lista(&self) {
        let guardada = self.puente.archivo(true).and_then(|ruta| match ruta {
            Some(ruta) => self
                .puente
                .pedir("guardar-lista", json!({ "Ruta": ruta }), &mut |_| {})
                .map(|fin| Some((fin["Programas"].as_u64().unwrap_or_default(), ruta))),
            None => Ok(None),
        });
        match guardada {
            Ok(Some((n, ruta))) => self.estado_buscar(tf!(
                "Lista guardada con {n} programas: {ruta}",
                "List saved with {n} programs: {ruta}"
            )),
            Ok(None) => {}
            Err(e) => self.estado_buscar(tf!("No se pudo guardar la lista: {e}", "Could not save the list: {e}")),
        }
    }

    pub fn abrir_lista(&self) {
        let abierta = self.puente.archivo(false).and_then(|ruta| match ruta {
            Some(ruta) => self.puente.pedir("leer-lista", json!({ "Ruta": ruta }), &mut |_| {}).map(Some),
            None => Ok(None),
        });
        match abierta {
            Ok(Some(fin)) => {
                let r: Vec<Encontrado> = serde_json::from_value(fin["Resultados"].clone()).unwrap_or_default();
                let mut texto = tf!("{} programas en la lista", "{} programs in the list", r.len());
                let fuera = fin["Fuera"].as_u64().unwrap_or_default();
                if fuera > 0 {
                    texto += &tf!("  ·  {fuera} de otros repositorios, omitidos", "  ·  {fuera} from other sources, skipped");
                }
                self.estado_buscar(texto);
                self.puente.recado(Recado::Lista(r));
            }
            Ok(None) => {}
            Err(e) => self.estado_buscar(tf!("No se pudo abrir la lista: {e}", "Could not open the list: {e}")),
        }
    }

    // ───────────────────────────── WinGestor ─────────────────────────────

    pub fn actualizar_app(&self) {
        match self.pedir("app-instalar", json!({})) {
            // msiexec necesita que esta ventana se cierre para sustituir el .exe; el MSI la vuelve a abrir.
            Ok(_) => self.puente.recado(Recado::Cerrar),
            Err(e) => self.estado(tf!("No se pudo actualizar WinGestor: {e}", "Could not update WinGestor: {e}")),
        }
    }
}

/// ¿Hay una versión nueva de WinGestor? Al abrir la ventana, sin ocupar ninguna pestaña.
pub fn buscar_version(envio: Envio) {
    std::thread::spawn(move || {
        let puente = Conexion(envio);
        match puente.pedir("app-buscar", json!({}), &mut |_| {}) {
            Ok(fin) => {
                if let Some(v) = fin["Version"].as_str() {
                    puente.recado(Recado::VersionNueva(v.to_owned()));
                }
            }
            Err(e) => registro::escribir(&tf!(
                "Ventana: no se pudo buscar una versión nueva de WinGestor: {e}",
                "Window: could not check for a new version of WinGestor: {e}"
            )),
        }
    });
}

fn omitir(paquetes: &mut Vec<Paquete>, abiertos: &[Abierto]) {
    let fuera: HashSet<usize> = abiertos.iter().map(|a| a.indice).collect();
    paquetes.retain(|p| !fuera.contains(&p.indice));
}

/// Lo que se va a hacer, para confirmarlo.
fn resumen(aplicables: &[Paquete], bloqueadas: &[Paquete]) -> String {
    fn lineas(lista: &[&Paquete], texto: impl Fn(&&Paquete) -> String) -> String {
        let mut t = vinetas(&lista[..lista.len().min(12)], texto);
        if lista.len() > 12 {
            t += &tf!("\n  • … y {} más", "\n  • … and {} more", lista.len() - 12);
        }
        t
    }
    let version = |p: &Paquete| p.version.clone().unwrap_or_default();

    let mut fuentes: Vec<(&str, usize)> = Vec::new();
    for p in aplicables {
        let nombre = p.nombre_fuente();
        match fuentes.iter_mut().find(|(f, _)| *f == nombre) {
            Some((_, n)) => *n += 1,
            None => fuentes.push((nombre, 1)),
        }
    }
    let fuentes: Vec<String> = fuentes.iter().map(|(f, n)| tf!("{n} de {f}", "{n} from {f}")).collect();
    let mut t = tf!(
        "Se van a actualizar {} elementos ({}).", "{} items will be updated ({}).",
        aplicables.len(),
        fuentes.join(", ")
    );

    let mayores: Vec<&Paquete> = aplicables.iter().filter(|p| p.mayor()).collect();
    if !mayores.is_empty() {
        t += t!(
            "\n\nCambian de versión mayor (pueden traer cambios incompatibles con scripts propios):\n",
            "\n\nMajor version changes (they may break your own scripts):\n"
        );
        t += &lineas(&mayores, |p| {
            let ia = match p.veredicto.as_deref() {
                Some("Segura") => t!("  (IA: segura)", "  (AI: safe)"),
                Some("Revisar") => t!("  (IA: revisar)", "  (AI: review)"),
                Some("No") => t!("  (IA: NO)", "  (AI: NO)"),
                _ => "",
            };
            format!("{} {} → {}{ia}", p.nombre, version(p), p.destino())
        });
    }
    let parciales: Vec<&Paquete> = aplicables.iter().filter(|p| p.parcial()).collect();
    if !parciales.is_empty() {
        t += t!(
            "\n\nNo pueden llegar a la última versión; subirán hasta la más nueva compatible:\n",
            "\n\nCannot reach the latest version; they will go up to the newest compatible one:\n"
        );
        t += &lineas(&parciales, |p| {
            tf!(
                "{} {} → {} (última: {})", "{} {} → {} (latest: {})",
                p.nombre,
                version(p),
                p.destino(),
                p.disponible.as_deref().unwrap_or_default()
            )
        });
    }
    if !bloqueadas.is_empty() {
        t += t!(
            "\n\nSe quedan como están (ninguna versión más nueva es compatible):\n",
            "\n\nStaying as they are (no newer version is compatible):\n"
        );
        let bloqueadas: Vec<&Paquete> = bloqueadas.iter().collect();
        t += &lineas(&bloqueadas, |p| {
            format!("{}: {}", p.nombre, p.nota.as_deref().unwrap_or_default())
        });
    }
    t
}

#[cfg(test)]
mod pruebas {
    use std::cell::RefCell;
    use std::collections::VecDeque;

    use super::*;

    /// Un motor y una ventana de mentira: contestan lo que se les prepara y apuntan lo que se les pide.
    #[derive(Default)]
    struct Falso {
        motor: RefCell<VecDeque<(&'static str, Result<Value, String>)>>,
        respuestas: RefCell<VecDeque<Respuesta>>,
        pedidos: RefCell<Vec<(String, Value)>>,
        preguntas: RefCell<Vec<Pregunta>>,
        estados: RefCell<Vec<String>>,
        otros: RefCell<Vec<Recado>>,
        archivo: Option<String>,
    }

    impl Puente for Falso {
        fn pedir(&self, orden: &str, datos: Value, evento: &mut dyn FnMut(&Value)) -> Result<Value, String> {
            self.pedidos.borrow_mut().push((orden.into(), datos));
            if orden == "cargar" {
                evento(&json!({"Tipo": "lista", "Paquetes": [], "Faltan": []}));
                return Ok(json!({"Errores": [], "Ayudante": true}));
            }
            let (esperada, r) = self.motor.borrow_mut().pop_front().expect("orden no esperada");
            assert_eq!(esperada, orden);
            r
        }

        fn preguntar(&self, p: Pregunta) -> Respuesta {
            self.preguntas.borrow_mut().push(p);
            self.respuestas.borrow_mut().pop_front().unwrap_or(Respuesta::Cerrar)
        }

        fn archivo(&self, _: bool) -> Result<Option<String>, String> {
            Ok(self.archivo.clone())
        }

        fn recado(&self, r: Recado) {
            match r {
                Recado::Estado(_, t) => self.estados.borrow_mut().push(t),
                r => self.otros.borrow_mut().push(r),
            }
        }
    }

    fn paquetes() -> Vec<Paquete> {
        let mut l: Vec<Paquete> = serde_json::from_value(json!([
            {"Nombre": "OBS Studio", "Version": "31.0", "Disponible": "32.0", "Fuente": "Winget", "Actualizable": true,
             "Seguridad": "Mayor", "Veredicto": "Revisar", "Desinstalable": true,
             "Anterior": {"Version": "30.2", "Fecha": "20/12/2026"}, "Dato": "winget"},
            {"Nombre": "requests", "Version": "2.1", "Disponible": "2.3", "DestinoPropio": "2.2", "Fuente": "Pip",
             "Actualizable": true, "Seguridad": "Parcial"},
            {"Nombre": "numpy", "Version": "1", "Disponible": "2", "Fuente": "Pip", "Actualizable": true,
             "Seguridad": "Bloqueada", "Nota": "lo fija scipy"},
            {"Nombre": "Slack", "Version": "4.1", "Disponible": "4.2", "Fuente": "Winget", "Actualizable": true}
        ]))
        .unwrap();
        for (i, p) in l.iter_mut().enumerate() {
            p.indice = i;
        }
        l
    }

    fn con(motor: Vec<(&'static str, Result<Value, String>)>, respuestas: Vec<Respuesta>, f: fn(&mut Tareas)) -> Falso {
        let falso = Falso {
            motor: RefCell::new(motor.into()),
            respuestas: RefCell::new(respuestas.into()),
            ..Falso::default()
        };
        f(&mut Tareas {
            puente: &falso,
            paquetes: paquetes(),
        });
        assert!(falso.motor.borrow().is_empty(), "quedan órdenes sin pedir");
        falso
    }

    fn ordenes(f: &Falso) -> Vec<String> {
        f.pedidos.borrow().iter().map(|(o, _)| o.clone()).collect()
    }

    fn abierta(id: u64, indice: u64, vinculados: &[&str]) -> Value {
        json!({"Id": id, "Indice": indice, "Descripcion": format!("programa {indice}"), "Vinculados": vinculados})
    }

    #[test]
    fn cancelar_no_toca_nada() {
        let f = con(vec![], vec![Respuesta::Cerrar], |t| t.actualizar(None));
        assert!(f.pedidos.borrow().is_empty());
        let texto = &f.preguntas.borrow()[0].texto;
        assert_eq!(
            texto,
            "Se van a actualizar 3 elementos (2 de winget, 1 de pip).\n\n\
             Cambian de versión mayor (pueden traer cambios incompatibles con scripts propios):\n  \
             • OBS Studio 31.0 → 32.0  (IA: revisar)\n\n\
             No pueden llegar a la última versión; subirán hasta la más nueva compatible:\n  \
             • requests 2.1 → 2.2 (última: 2.3)\n\n\
             Se quedan como están (ninguna versión más nueva es compatible):\n  \
             • numpy: lo fija scipy"
        );
    }

    #[test]
    fn omitir_los_abiertos_actualiza_el_resto() {
        let f = con(
            vec![
                ("abiertos", Ok(json!({"Abiertas": [abierta(0, 3, &[])]}))),
                ("actualizar", Ok(json!({"Fallos": []}))),
            ],
            vec![Respuesta::Principal, Respuesta::Secundaria],
            |t| t.actualizar(None),
        );
        let p = f.pedidos.borrow();
        // Solo se mira si están abiertos los programas; numpy, bloqueado, no se toca nunca.
        assert_eq!(p[0].1["Indices"], json!([0, 3]));
        assert_eq!(p[1].1, json!({"Indices": [0, 1], "Reabrir": []}));
        assert_eq!(p[2].0, "cargar");
    }

    #[test]
    fn cancelar_con_programas_abiertos_no_actualiza() {
        let f = con(
            vec![("abiertos", Ok(json!({"Abiertas": [abierta(0, 3, &[])]})))],
            vec![Respuesta::Principal, Respuesta::Cerrar],
            |t| t.actualizar(Some(&[3])),
        );
        assert_eq!(ordenes(&f), ["abiertos"]);
    }

    #[test]
    fn cierra_y_reabre_pero_solo_fuerza_si_se_pide() {
        let motor = || {
            vec![
                ("abiertos", Ok(json!({"Abiertas": [abierta(7, 0, &[]), abierta(8, 3, &[])]}))),
                ("cerrar", Ok(json!({"Siguen": [8]}))),
            ]
        };
        let mut sin = motor();
        sin.push(("actualizar", Ok(json!({"Fallos": []}))));
        let f = con(
            sin,
            vec![Respuesta::Principal, Respuesta::Principal, Respuesta::Cerrar],
            |t| t.actualizar(None),
        );
        assert_eq!(f.pedidos.borrow()[2].1, json!({"Indices": [0, 1], "Reabrir": [7]}));

        let mut forzando = motor();
        forzando.push(("forzar", Ok(json!({}))));
        forzando.push(("actualizar", Ok(json!({"Fallos": []}))));
        let f = con(
            forzando,
            vec![Respuesta::Principal, Respuesta::Principal, Respuesta::Principal],
            |t| t.actualizar(None),
        );
        assert_eq!(f.pedidos.borrow()[2].1, json!({"Abiertas": [8]}));
        assert_eq!(f.pedidos.borrow()[3].1, json!({"Indices": [0, 1, 3], "Reabrir": [7, 8]}));
    }

    #[test]
    fn reintenta_si_otro_programa_usaba_sus_archivos() {
        let f = con(
            vec![
                ("abiertos", Ok(json!({"Abiertas": []}))),
                ("actualizar", Ok(json!({"Fallos": ["OBS Studio (32.0): error 6", "requests: sin red"]}))),
                ("abiertos", Ok(json!({"Abiertas": [abierta(1, 0, &["Slack"])]}))),
                ("cerrar", Ok(json!({"Siguen": []}))),
                ("actualizar", Ok(json!({"Fallos": []}))),
            ],
            vec![Respuesta::Principal, Respuesta::Principal],
            |t| t.actualizar(Some(&[0, 1])),
        );
        let p = f.pedidos.borrow();
        assert_eq!(p[2].1, json!({"Indices": [0], "Vinculados": true}));
        assert_eq!(p[4].1, json!({"Indices": [0], "Reabrir": [1]}));
        // El fallo que no tenía que ver se cuenta al final.
        assert_eq!(f.preguntas.borrow().last().unwrap().texto, "• requests: sin red");
    }

    #[test]
    fn la_revision_propone_solo_las_seguras() {
        let f = con(
            vec![
                (
                    "revisar",
                    Ok(json!({"Veredictos": [
                        {"Indice": 0, "Veredicto": "No", "MotivoIa": "rompe"},
                        {"Indice": 3, "Veredicto": "Segura", "MotivoIa": "arreglos"}
                    ], "Errores": ["requests: sin sesión"]})),
                ),
                ("abiertos", Ok(json!({"Abiertas": []}))),
                ("actualizar", Ok(json!({"Fallos": []}))),
            ],
            vec![Respuesta::Principal],
            |t| t.revisar(&[], true),
        );
        let p = &f.preguntas.borrow()[0];
        assert_eq!(p.principal.as_deref(), Some("Actualizar las 1 seguras"));
        assert!(p.texto.contains("⛔ No actualizar (1):\n  • OBS Studio 31.0 → 32.0"), "{}", p.texto);
        assert!(p.texto.ends_with("No se han podido revisar:\n  • requests: sin sesión"));
        assert_eq!(f.pedidos.borrow()[2].1["Indices"], json!([3]));
    }

    #[test]
    fn ignorar_y_dejar_de_ignorar() {
        let f = con(vec![], vec![Respuesta::Cerrar], |t| t.ignorar(&[0], true));
        assert!(f.pedidos.borrow().is_empty());

        let hecho = || Ok(json!({"Ignoradas": [{"Indice": 0, "Ignorada": "Version"}]}));
        let f = con(vec![("ignorar", hecho())], vec![Respuesta::Principal], |t| t.ignorar(&[0], true));
        assert_eq!(f.pedidos.borrow()[0].1, json!({"Indices": [0], "Como": "Version"}));
        assert!(matches!(&f.otros.borrow()[0], Recado::Ignoradas(l) if l[..] == [(0, Some("Version".into()))]));

        let f = con(vec![("ignorar", hecho())], vec![Respuesta::Secundaria], |t| t.ignorar(&[0, 1], true));
        assert_eq!(f.pedidos.borrow()[0].1["Como"], "Siempre");

        // Volver a proponerlas no pregunta nada.
        let f = con(vec![("ignorar", hecho())], vec![], |t| t.ignorar(&[0], false));
        assert_eq!(f.pedidos.borrow()[0].1["Como"], Value::Null);
        assert!(f.preguntas.borrow().is_empty());
    }

    #[test]
    fn si_uno_no_se_instala_sigue_con_los_demas() {
        let f = con(
            vec![("instalar", Err("sin red".into())), ("instalar", Ok(json!({})))],
            vec![Respuesta::Principal],
            |t| {
                let l: Vec<Encontrado> = serde_json::from_value(json!([
                    {"Name": "Uno", "Id": "A.Uno", "Source": "winget"},
                    {"Name": "Dos", "Id": "A.Dos", "Source": "msstore"}
                ]))
                .unwrap();
                t.instalar_varios(&l);
            },
        );
        assert_eq!(f.pedidos.borrow()[1].1, json!({"Id": "A.Dos", "Origen": "msstore"}));
        assert!(matches!(&f.otros.borrow()[..], [Recado::Instalado(id)] if id == "A.Dos"));
        assert_eq!(f.preguntas.borrow()[1].texto, "• Uno (sin red)");
        assert_eq!(f.estados.borrow().last().unwrap(), "Instalados 1 de 2. Han fallado 1.");
    }

    #[test]
    fn listas_de_programas() {
        // Se cancela el cuadro de Windows.
        let f = con(vec![], vec![], |t| {
            t.guardar_lista();
            t.abrir_lista();
        });
        assert!(f.pedidos.borrow().is_empty());

        let falso = Falso {
            motor: RefCell::new(
                vec![
                    ("guardar-lista", Ok(json!({"Programas": 2}))),
                    ("leer-lista", Ok(json!({"Resultados": [{"Name": "Uno", "Id": "A.Uno"}], "Fuera": 1}))),
                ]
                .into(),
            ),
            archivo: Some(r"C:\x.json".into()),
            ..Falso::default()
        };
        let t = Tareas {
            puente: &falso,
            paquetes: paquetes(),
        };
        t.guardar_lista();
        t.abrir_lista();
        assert_eq!(falso.pedidos.borrow()[1].1, json!({"Ruta": r"C:\x.json"}));
        assert_eq!(
            falso.estados.borrow()[..],
            [
                r"Lista guardada con 2 programas: C:\x.json",
                "1 programas en la lista  ·  1 de otros repositorios, omitidos"
            ]
        );
        assert!(matches!(&falso.otros.borrow()[..], [Recado::Lista(l)] if l.len() == 1));
    }

    #[test]
    fn versiones_anteriores_y_desinstalar() {
        let f = con(vec![("anterior", Ok(json!({})))], vec![Respuesta::Principal], |t| t.anterior(0, false));
        assert!(f.preguntas.borrow()[0].texto.ends_with("permiso de administrador."));
        assert_eq!(f.estados.borrow().last().unwrap(), "OBS Studio ha vuelto a la versión 30.2.");

        let f = con(
            vec![("desinstalar", Ok(json!({"Cancelada": true})))],
            vec![Respuesta::Principal],
            |t| t.desinstalar(3),
        );
        assert_eq!(ordenes(&f), ["desinstalar"]);
        assert_eq!(f.estados.borrow().last().unwrap(), "Desinstalación cancelada.");
    }
}
