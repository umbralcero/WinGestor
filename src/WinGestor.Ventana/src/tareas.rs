//! Lo que hacen los botones: cada tarea va en su hilo, le pide cosas al motor, pregunta en la ventana y espera la
//! respuesta. Hablan con el resto por un [`Puente`]: así se prueban sin motor ni ventana.

use std::collections::HashSet;

use serde_json::{Value, json};

use crate::modelo::{Encontrado, Paquete};
use crate::motor::Motor;
use crate::recado::{Envio, Pregunta, Recado, Respuesta, Veredicto};
use crate::registro;

pub const INSTALADOS: usize = 0;
pub const BUSCAR: usize = 1;

pub trait Puente {
    /// Pide algo al motor y espera a que termine.
    fn pedir(&self, orden: &str, datos: Value, evento: &mut dyn FnMut(&Value)) -> Result<Value, String>;
    fn preguntar(&self, p: Pregunta) -> Respuesta;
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
            cerrar: "Cancelar".into(),
        }) == Respuesta::Principal
    }

    fn estos(&self, indices: &[usize]) -> Vec<Paquete> {
        indices.iter().filter_map(|i| self.paquetes.get(*i)).cloned().collect()
    }

    // ───────────────────────────── La lista ─────────────────────────────

    pub fn cargar(&mut self) {
        self.estado("Buscando programas y módulos instalados y comprobando actualizaciones…");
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
                    "Cargando…".to_owned()
                } else {
                    format!("Cargando… {} elementos hasta ahora", paquetes.len())
                };
                let texto = format!("{hasta} · falta: {}", faltan.join(", "));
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
            format!("  ·  Errores: {}", errores.join("; "))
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
        self.puente.recado(Recado::Contar(format!(
            "  ·  IA: {} de {} actualizaciones parecen seguras",
            seguras.len(),
            mirados.len()
        )));

        let mut partes: Vec<String> = [
            ("Segura", "✅ Seguras"),
            ("Revisar", "🔍 Para revisar (no se aplican solas)"),
            ("No", "⛔ No actualizar"),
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
            partes.push(format!(
                "No se han podido revisar:\n{}",
                vinetas(&errores, String::clone)
            ));
        }
        if partes.is_empty() {
            partes.push("No hay actualizaciones pendientes de revisar.".into());
        }

        let respuesta = self.puente.preguntar(Pregunta {
            titulo: "Revisión con IA".into(),
            texto: partes.join("\n\n"),
            principal: (!seguras.is_empty()).then(|| format!("Actualizar las {} seguras", seguras.len())),
            secundaria: None,
            cerrar: "Cerrar".into(),
        });
        if respuesta == Respuesta::Principal {
            self.preparar(seguras);
        }
    }

    // ───────────────────────────── Actualizar ─────────────────────────────

    /// Las elegidas o, con `None`, todo lo que se puede aplicar (las bloqueadas se explican).
    pub fn actualizar(&mut self, elegidas: Option<&[usize]>) {
        let (titulo, lista) = match elegidas {
            Some(i) => ("Actualizar selección", self.estos(i)),
            None => ("Actualizar todo", self.paquetes.clone()),
        };
        let (aplicables, bloqueadas): (Vec<_>, Vec<_>) = lista
            .into_iter()
            .filter(Paquete::hay_actualizacion)
            .partition(Paquete::aplicable);
        if self.confirmar(titulo, resumen(&aplicables, &bloqueadas), "Actualizar") {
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
        self.estado(format!("Cerrando {}…", descripciones(abiertos)));
        let ids: Vec<u64> = abiertos.iter().map(|a| a.id).collect();
        let fin = self.pedir("cerrar", json!({"Abiertas": ids, "Segundos": 15}))?;
        let siguen = numeros(&fin["Siguen"]);
        Ok(abiertos.iter().filter(|a| siguen.contains(&a.id)).cloned().collect())
    }

    /// Los instaladores fallan si el programa está abierto: antes de actualizar se ofrece cerrar los que lo estén (y
    /// volver a abrirlos al terminar), omitirlos o cancelar.
    fn preparar(&mut self, mut paquetes: Vec<Paquete>) {
        self.estado("Comprobando si hay programas abiertos…");
        let programas: Vec<Paquete> = paquetes.iter().filter(|p| p.es_programa()).cloned().collect();
        // Los que solo usan archivos de otro (vinculados) se miran después, si su actualización falla.
        let abiertos = match self.abiertos(&programas, false) {
            Ok(a) => a,
            Err(e) => {
                self.estado(format!("No se pudo comprobar qué programas están abiertos: {e}"));
                return;
            }
        };
        let mut reabrir = Vec::new();
        if !abiertos.is_empty() {
            let respuesta = self.puente.preguntar(Pregunta {
                titulo: "Programas abiertos".into(),
                texto: format!(
                    "Estos programas están abiertos (o hay otros usando sus archivos) y no se pueden actualizar \
                     así:\n{}\n\n«Cerrar y actualizar» los cierra como si pulsaras la X (te avisarán si hay algo sin \
                     guardar) y los vuelve a abrir al terminar.",
                    vinetas(&abiertos, |a| a.descripcion.clone())
                ),
                principal: Some("Cerrar y actualizar".into()),
                secundaria: Some("Omitirlos".into()),
                cerrar: "Cancelar".into(),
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
                            self.estado(format!("No se pudieron cerrar los programas: {e}"));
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
            self.estado("No se ha actualizado nada.");
            return;
        }
        self.aplicar(paquetes, reabrir, true);
    }

    fn forzar(&self, siguen: &[Abierto]) -> bool {
        let respuesta = self.puente.preguntar(Pregunta {
            titulo: "No se han cerrado".into(),
            texto: format!(
                "Estos programas siguen abiertos con una ventana (quizá esperan una respuesta):\n{}\n\n¿Forzar el \
                 cierre? Se perdería lo que no esté guardado en ellos.",
                vinetas(siguen, |a| a.descripcion.clone())
            ),
            principal: Some("Forzar cierre".into()),
            secundaria: None,
            cerrar: "Omitirlos".into(),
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
            Err(e) => vec![format!("No se pudo actualizar: {e}")],
        };
        if reintentar && self.reintentar(&paquetes, &fallos) {
            return;
        }
        self.cargar();
        if !fallos.is_empty() {
            self.puente.recado(Recado::Sumar(format!(
                "  ·  Fallaron {} (detalles en la ventana)",
                fallos.len()
            )));
            self.contar_fallos(&fallos);
        }
    }

    fn contar_fallos(&self, fallos: &[String]) {
        let lineas: Vec<String> = fallos.iter().map(|f| format!("• {f}")).collect();
        self.puente.preguntar(Pregunta::aviso(
            "Algunas actualizaciones no se han podido aplicar",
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
            titulo: "Otros programas usan sus archivos".into(),
            texto: format!(
                "No se ha podido actualizar porque otros programas tienen abiertos sus archivos:\n{}\n\n«Cerrar y \
                 reintentar» los cierra como si pulsaras la X (te avisarán si hay algo sin guardar), vuelve a intentar \
                 la actualización y los abre de nuevo al terminar.",
                vinetas(&abiertos, |a| a.descripcion.clone())
            ),
            principal: Some("Cerrar y reintentar".into()),
            secundaria: None,
            cerrar: "Ahora no".into(),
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
        let texto = format!(
            "¿Volver a instalar {} {}? Ahora tienes la {} (actualizada el {}).\n\nCierra el programa antes. WinGestor \
             la seguirá proponiendo como actualización, pero no la aplicará sola mientras sea esta misma versión.{}",
            p.nombre,
            anterior.version,
            p.version.as_deref().unwrap_or_default(),
            anterior.fecha,
            if de_todo_el_equipo && !ayudante {
                "\n\nEstá instalado para todo el equipo: Windows te pedirá permiso de administrador."
            } else {
                ""
            }
        );
        if !self.confirmar("Volver a la versión anterior", texto, "Volver a la anterior") {
            return;
        }
        self.estado(format!("Instalando {} {}…", p.nombre, anterior.version));
        match self.pedir("anterior", json!({ "Indice": indice })) {
            Ok(_) => {
                self.cargar();
                self.estado(format!("{} ha vuelto a la versión {}.", p.nombre, anterior.version));
            }
            Err(e) => self.estado(format!("No se pudo volver a {} {}: {e}", p.nombre, anterior.version)),
        }
    }

    pub fn desinstalar(&mut self, indice: usize) {
        let Some(p) = self.paquetes.get(indice).cloned() else {
            return;
        };
        let texto = format!("¿Desinstalar «{}»?\n\nOrigen: {}", p.nombre, p.nombre_fuente());
        if !self.confirmar("Desinstalar", texto, "Desinstalar") {
            return;
        }
        self.estado(format!("Desinstalando {}…", p.nombre));
        match self.pedir("desinstalar", json!({ "Indice": indice })) {
            // Se ha rechazado el aviso de permisos del desinstalador.
            Ok(fin) if fin["Cancelada"] == true => self.estado("Desinstalación cancelada."),
            Ok(_) => self.cargar(),
            Err(e) => self.estado(format!("Error al desinstalar {}: {e}", p.nombre)),
        }
    }

    // ───────────────────────────── Buscar e instalar ─────────────────────────────

    fn estado_buscar(&self, texto: impl Into<String>) {
        self.puente.recado(Recado::Estado(BUSCAR, texto.into()));
    }

    pub fn buscar(&self, texto: &str) {
        self.estado_buscar(format!("Buscando «{texto}»…"));
        match self.puente.pedir("buscar", json!({ "Texto": texto }), &mut |_| {}) {
            Ok(fin) => {
                let r: Vec<Encontrado> = serde_json::from_value(fin["Resultados"].clone()).unwrap_or_default();
                self.estado_buscar(match r.len() {
                    0 => "No se ha encontrado nada.".into(),
                    100 => {
                        "Se muestran los 100 primeros resultados: afina la búsqueda si no ves lo que buscas.".to_owned()
                    }
                    n => format!("{n} resultados."),
                });
                self.puente.recado(Recado::Resultados(r));
            }
            Err(e) => self.estado_buscar(format!("Error al buscar: {e}")),
        }
    }

    pub fn instalar(&self, p: &Encontrado) {
        let origen = p.source.as_deref().unwrap_or_default();
        let texto = format!(
            "¿Instalar «{}» {}?\n\nId: {}\nOrigen: {origen}\n\nComprueba que el Id corresponde al fabricante que \
             esperas: en los repositorios hay paquetes con nombres parecidos.",
            p.name,
            p.version.as_deref().unwrap_or_default(),
            p.id
        );
        if !self.confirmar("Instalar", texto, "Instalar") {
            return;
        }
        self.estado_buscar(format!(
            "Instalando {}… (puede aparecer un aviso de Windows pidiendo permisos)",
            p.name
        ));
        let datos = json!({"Id": p.id, "Origen": p.source});
        match self.puente.pedir("instalar", datos, &mut |_| {}) {
            Ok(_) => {
                self.estado_buscar(format!("{} se ha instalado correctamente.", p.name));
                self.puente.recado(Recado::Instalado(p.id.clone()));
            }
            Err(e) => self.estado_buscar(format!("Error al instalar {}: {e}", p.name)),
        }
    }

    // ───────────────────────────── WinGestor ─────────────────────────────

    pub fn actualizar_app(&self) {
        match self.pedir("app-instalar", json!({})) {
            // msiexec necesita que esta ventana se cierre para sustituir el .exe; el MSI la vuelve a abrir.
            Ok(_) => self.puente.recado(Recado::Cerrar),
            Err(e) => self.estado(format!("No se pudo actualizar WinGestor: {e}")),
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
            Err(e) => registro::escribir(&format!(
                "Ventana: no se pudo buscar una versión nueva de WinGestor: {e}"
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
            t += &format!("\n  • … y {} más", lista.len() - 12);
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
    let fuentes: Vec<String> = fuentes.iter().map(|(f, n)| format!("{n} de {f}")).collect();
    let mut t = format!(
        "Se van a actualizar {} elementos ({}).",
        aplicables.len(),
        fuentes.join(", ")
    );

    let mayores: Vec<&Paquete> = aplicables.iter().filter(|p| p.mayor()).collect();
    if !mayores.is_empty() {
        t += "\n\nCambian de versión mayor (pueden traer cambios incompatibles con scripts propios):\n";
        t += &lineas(&mayores, |p| {
            let ia = match p.veredicto.as_deref() {
                Some("Segura") => "  (IA: segura)",
                Some("Revisar") => "  (IA: revisar)",
                Some("No") => "  (IA: NO)",
                _ => "",
            };
            format!("{} {} → {}{ia}", p.nombre, version(p), p.destino())
        });
    }
    let parciales: Vec<&Paquete> = aplicables.iter().filter(|p| p.parcial()).collect();
    if !parciales.is_empty() {
        t += "\n\nNo pueden llegar a la última versión; subirán hasta la más nueva compatible:\n";
        t += &lineas(&parciales, |p| {
            format!(
                "{} {} → {} (última: {})",
                p.nombre,
                version(p),
                p.destino(),
                p.disponible.as_deref().unwrap_or_default()
            )
        });
    }
    if !bloqueadas.is_empty() {
        t += "\n\nSe quedan como están (ninguna versión más nueva es compatible):\n";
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
