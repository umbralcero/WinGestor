//! Comprobación del agente (`WinGestor.Motor.exe --comprobar`): la lanza el icono junto al reloj cuando toca, y se
//! cierra en cuanto no queda nada que hacer.
//!
//! Busca actualizaciones y aplica en silencio las que permita la configuración. Si un programa está abierto no lo
//! toca: muestra la ventanita ([`dialogo`]) para reiniciarlo ahora o más tarde, y si lo cierras tú antes, lo actualiza
//! en ese momento sin preguntar. Mientras haya programas así pendientes, sigue en marcha (mira cada 30 s).
//!
//! Argumentos: `--completa` (buscar ya), `--app` (mirar si hay versión nueva de WinGestor), `--buscar-version` /
//! `--instalar-version` (desde el menú del icono). Cuenta lo que hace al icono por su tubería ([`canal`]) y guarda lo
//! que hay que recordar en [`Estado`]. Si el icono se cierra de golpe, termina lo que esté haciendo y se cierra.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use crate::abiertos::{self, Abierta};
use crate::ajustes::{Ajustes, Proveedor};
use crate::bloqueo::Bloqueo;
use crate::estado::Estado;
use crate::modelo::{Fuente, Paquete};
use crate::util::{self, ahora};
use crate::{app, canal, catalogo, dialogo, ia, ignoradas, ocupado, registro, servicio};

/// Se está aplicando algo: "salir" espera a que termine (no se corta una instalación a medias).
static TRABAJANDO: AtomicBool = AtomicBool::new(false);
/// Se ha pedido salir mientras se trabajaba.
static SALIR: AtomicBool = AtomicBool::new(false);

const CADA: Duration = Duration::from_secs(30);

/// Un programa abierto con una actualización pendiente.
struct Pendiente {
    paquete: Paquete,
    /// No se pregunta antes de esta hora (lo pospusiste).
    preguntar_despues: i64,
    /// Si pulsaste «Reiniciar» pero el programa tardó en cerrarse (p. ej. preguntaba "¿cerrar 30 pestañas?"), lo que
    /// hay que volver a abrir cuando por fin se cierre, hasta `reabrir_hasta`.
    reabrir: Vec<String>,
    reabrir_hasta: i64,
}

impl Pendiente {
    fn nuevo(paquete: Paquete, preguntar_despues: i64) -> Self {
        Self {
            paquete,
            preguntar_despues,
            reabrir: Vec::new(),
            reabrir_hasta: 0,
        }
    }
}

struct Comprobacion {
    ajustes: Ajustes,
    estado: Estado,
    /// Por clave de paquete (ordenado: la ventanita siempre en el mismo orden).
    pendientes: BTreeMap<String, Pendiente>,
    /// Paquetes cuya última actualización falló: la próxima vez se mira también si otros programas tienen abiertos
    /// sus archivos (Slack con la cámara virtual de OBS) y se pregunta si cerrarlos. Se guarda en disco.
    fallidos: HashSet<String>,
    siguiente_completa: i64,
    siguiente_app: i64,
    app_nueva: Option<app::Version>,
    /// Por qué se está esperando (juego, pantalla completa…).
    en_espera: Option<&'static str>,
    /// El icono se ha cerrado sin avisar: se termina lo que se está haciendo y se sale.
    sin_icono: bool,
}

/// Punto de entrada. Una sola comprobación a la vez por sesión (el icono no lanza otra, pero por si acaso).
pub fn ejecutar(argumentos: &[String]) -> i32 {
    let Some(_unica) = Unica::tomar() else {
        return 0;
    };
    let tiene = |a: &str| argumentos.iter().any(|x| x == a);

    let (enviar, ordenes) = mpsc::channel();
    canal::escuchar(enviar);

    let mut c = Comprobacion::nueva(tiene("--completa"), tiene("--app"));
    if tiene("--buscar-version") {
        c.trabajar(|c| c.buscar_app(true));
    } else if tiene("--instalar-version") {
        c.trabajar(Comprobacion::instalar_encontrada);
    } else {
        c.tick();
    }

    while !c.terminado() {
        match ordenes.recv_timeout(CADA) {
            Ok(orden) => {
                if c.orden(&orden) {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => c.tick(),
            // Sin icono no llega nada: se sigue mirando cada 30 s.
            Err(RecvTimeoutError::Disconnected) => {
                std::thread::sleep(CADA);
                c.tick();
            }
        }
    }
    c.guardar();
    0
}

impl Comprobacion {
    fn nueva(completa: bool, app_ya: bool) -> Self {
        let ajustes = Ajustes::cargar();
        let mut estado = Estado::cargar();
        let ahora = ahora();
        let siguiente_completa = if completa {
            ahora
        } else {
            estado
                .siguiente_comprobacion
                .or_else(|| {
                    estado
                        .ultima_comprobacion
                        .map(|u| u + i64::from(ajustes.interval_minutes) * 60)
                })
                .unwrap_or(ahora)
        };
        let siguiente_app = if app_ya {
            ahora
        } else {
            estado.siguiente_app.unwrap_or(ahora + 86_400)
        };
        estado.hay_repositorio = app::repositorio().is_some();
        Self {
            ajustes,
            estado,
            pendientes: BTreeMap::new(),
            fallidos: cargar_fallidos(),
            siguiente_completa,
            siguiente_app,
            app_nueva: None,
            en_espera: None,
            sin_icono: false,
        }
    }

    /// Se ha acabado: no se trabaja, no hay ventanita y no queda nada pendiente (o el icono ya no está).
    fn terminado(&self) -> bool {
        SALIR.load(Ordering::SeqCst) || self.pendientes.is_empty() || self.sin_icono
    }

    /// Una orden del icono. True si hay que salir ya.
    fn orden(&mut self, orden: &str) -> bool {
        match orden {
            "salir" => return true,
            "desconectado" => self.sin_icono = true,
            "buscar" => {
                self.siguiente_completa = ahora();
                self.tick();
            }
            "intervalo" => {
                self.ajustes = Ajustes::cargar();
                self.siguiente_completa = self.estado.ultima_comprobacion.unwrap_or_else(ahora)
                    + i64::from(self.ajustes.interval_minutes) * 60;
                self.guardar();
            }
            "buscar-version" => self.trabajar(|c| c.buscar_app(true)),
            "instalar-version" => self.trabajar(Comprobacion::instalar_encontrada),
            _ => {}
        }
        false
    }

    // ------------------------------------------------------------------ Ciclo

    fn tick(&mut self) {
        // La configuración se cambia desde el menú del icono y desde la ventana (otros procesos): se relee siempre.
        self.ajustes = Ajustes::cargar();
        if self.ajustes.paused {
            self.pendientes.clear();
            return;
        }
        // Jugando o a pantalla completa: se espera, sin ventanitas ni instaladores. Sin programas pendientes no hace
        // falta seguir en marcha: el icono vuelve a lanzarla cuando acabes.
        if let Some(motivo) = ocupado::motivo() {
            if self.en_espera.is_none() {
                registro::escribir(&tf!("En espera: {motivo}", "Waiting: {motivo}"));
            }
            self.en_espera = Some(motivo);
            self.mostrar(&tf!(
                "En espera mientras {motivo}",
                "Waiting while {motivo}"
            ));
            self.guardar();
            return;
        }
        if self.en_espera.take().is_some() {
            registro::escribir(t!("Fin de la espera: se sigue", "Done waiting: resuming"));
        }
        self.trabajar(|c| {
            if ahora() >= c.siguiente_completa {
                c.completa();
            } else {
                c.procesar_pendientes();
            }
            if ahora() >= c.siguiente_app {
                c.buscar_app(false);
            }
        });
    }

    /// Hace un trabajo, guarda el estado y anota cualquier fallo inesperado (un pánico no cierra la comprobación
    /// sin dejar rastro).
    fn trabajar(&mut self, trabajo: impl FnOnce(&mut Self)) {
        TRABAJANDO.store(true, Ordering::SeqCst);
        let resultado = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| trabajo(self)));
        TRABAJANDO.store(false, Ordering::SeqCst);
        if resultado.is_err() {
            self.mostrar(t!(
                "Error inesperado (detalles en el registro)",
                "Unexpected error (details in the log)"
            ));
        }
        self.guardar();
    }

    fn completa(&mut self) {
        self.mostrar(t!("Buscando actualizaciones…", "Checking for updates…"));
        // Si estás actualizando desde la ventana principal, se reintenta en 5 minutos.
        let Some(bloqueo) = Bloqueo::intentar() else {
            self.siguiente_completa = ahora() + 5 * 60;
            let texto = t!(
                "La ventana principal está actualizando; se reintentará en 5 minutos",
                "The main window is updating; will retry in 5 minutes"
            );
            self.mostrar(texto);
            self.estado.estado = Some(texto.to_owned());
            return;
        };

        let carga = catalogo::cargar_todo();
        for e in &carga.errores {
            registro::escribir(&tf!("Error al cargar {e}", "Error loading {e}"));
        }
        // Fuentes que no han cargado (p. ej. sin red al volver de la suspensión): sus pendientes se conservan.
        let fuentes_fallidas: HashSet<String> = carga
            .errores
            .iter()
            .map(|e| e.split(':').next().unwrap_or_default().to_lowercase())
            .collect();
        let mut paquetes = carga.paquetes;

        // La IA (si está configurada) revisa las actualizaciones en segundo plano, sin avisar. Lo que no le dé tiempo
        // a revisar queda para la siguiente comprobación.
        if self.ajustes.ai.provider != Proveedor::None {
            self.mostrar(t!(
                "La IA está revisando las actualizaciones…",
                "The AI is reviewing the updates…"
            ));
            let responde = ia::revisar(
                &mut paquetes,
                &self.ajustes.ai,
                &|t| canal::estado(t),
                &|| SALIR.load(Ordering::SeqCst),
            );
            // Si la IA no responde (sesión caducada, sin red…), no se deja todo parado: reglas de siempre.
            self.ajustes.ai.responde = responde;
            if !responde {
                registro::escribir(t!(
                    "La IA no responde: esta vez se aplican las reglas de siempre",
                    "The AI is not responding: the usual rules apply this time"
                ));
            }
        } else {
            ia::aplicar_guardados(&mut paquetes);
        }

        let mut solas: Vec<Paquete> = paquetes
            .iter()
            .filter(|p| self.ajustes.aplicar_sola(p))
            .cloned()
            .collect();
        for p in solas.iter().filter(|p| self.ajustes.aprobada_por_ia(p)) {
            registro::escribir(&tf!(
                "La IA aprueba {} {} → {}: {}",
                "The AI approves {} {} → {}: {}",
                p.nombre,
                p.version.as_deref().unwrap_or_default(),
                p.destino().unwrap_or_default(),
                p.motivo_ia.as_deref().unwrap_or_default()
            ));
        }

        // Los programas de winget instalados para todo el equipo necesitan administrador. La comprobación no pide UAC:
        // sin el servicio, se dejan para la ventana (que tiene su ayudante con un solo aviso al abrirla). Así tampoco
        // se ofrece cerrar un programa que después no se podría actualizar.
        let mut de_admin = Vec::new();
        if !servicio::disponible() {
            let (admin, resto): (Vec<Paquete>, Vec<Paquete>) =
                solas.into_iter().partition(necesita_admin);
            de_admin = admin;
            solas = resto;
        }
        let revisar: Vec<&Paquete> = paquetes
            .iter()
            .filter(|p| p.aplicable() && !self.ajustes.aplicar_sola(p))
            .collect();

        // Los programas abiertos no se tocan: quedan pendientes de la ventanita.
        let abiertas = abiertos::buscar(&solas, &|p| self.fallidos.contains(&p.clave()));
        let abiertas_ids: HashSet<usize> = abiertas.iter().map(|a| a.indice).collect();
        let mut abiertos_ya = Vec::new();
        let mut aplicar = Vec::new();
        for (i, p) in solas.into_iter().enumerate() {
            if abiertas_ids.contains(&i) {
                abiertos_ya.push(p)
            } else {
                aplicar.push(p)
            }
        }
        self.renovar_pendientes(abiertos_ya, &fuentes_fallidas);

        let fallos = if aplicar.is_empty() {
            Vec::new()
        } else {
            catalogo::actualizar(&mut aplicar, None, sin_ayudante(), &|t| canal::estado(t))
        };
        drop(bloqueo);

        let ultima = ahora();
        self.estado.ultima_comprobacion = Some(ultima);
        // Si alguna fuente ha fallado al cargar (normalmente la red aún no está lista), se reintenta pronto.
        let intervalo = i64::from(self.ajustes.interval_minutes.max(1)) * 60;
        self.siguiente_completa = ultima
            + if fuentes_fallidas.is_empty() {
                intervalo
            } else {
                intervalo.min(5 * 60)
            };
        registro::escribir(&tf!(
            "Comprobación: {} aplicadas ahora, {} fallos, {} esperando a que se cierre el \
             programa, {} para revisar. Siguiente: {}",
            "Check: {} applied now, {} failures, {} waiting for the program to close, {} to \
             review. Next: {}",
            aplicar.len(),
            fallos.len(),
            self.pendientes.len(),
            revisar.len(),
            util::hora_minuto(self.siguiente_completa)
        ));
        self.informar(&aplicar, &fallos);
        self.encolar_bloqueados_por_otros(&aplicar);
        self.avisar_revision(&revisar);
        if !de_admin.is_empty() {
            let mut claves: Vec<String> = de_admin
                .iter()
                .map(|p| format!("{}={}", p.clave(), p.destino().unwrap_or_default()))
                .collect();
            claves.sort();
            if self
                .estado
                .anotar_aviso(&format!("admin|{}", claves.join(",")))
            {
                let nombres: Vec<&str> = de_admin.iter().map(|p| p.nombre.as_str()).collect();
                registro::escribir(&tf!(
                    "Para abrir WinGestor (necesitan administrador): {}",
                    "Waiting for WinGestor to be opened (administrator needed): {}",
                    nombres.join(", ")
                ));
                canal::avisar(
                    &tf!(
                        "{} programa(s) se actualizarán al abrir WinGestor",
                        "{} program(s) will be updated when you open WinGestor",
                        de_admin.len()
                    ),
                    &tf!(
                        "{}. Están instalados para todo el equipo y necesitan permiso de \
                         administrador. Pulsa aquí para abrirlo.",
                        "{}. They are installed for all users and need administrator permission. \
                         Click here to open it.",
                        nombres
                            .iter()
                            .take(5)
                            .copied()
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    false,
                );
            }
        }
        self.en_reposo();
        self.procesar_pendientes();
    }

    /// Sustituye la lista de pendientes conservando lo pospuesto por el usuario y lo de las fuentes que no han cargado.
    fn renovar_pendientes(&mut self, abiertos: Vec<Paquete>, fuentes_fallidas: &HashSet<String>) {
        let mut nuevos = BTreeMap::new();
        for p in abiertos {
            let clave = p.clave();
            let pendiente = match self.pendientes.remove(&clave) {
                Some(viejo) => Pendiente {
                    paquete: p,
                    ..viejo
                },
                None => Pendiente::nuevo(p, ahora()),
            };
            nuevos.insert(clave, pendiente);
        }
        for (clave, viejo) in std::mem::take(&mut self.pendientes) {
            if fuentes_fallidas.contains(&viejo.paquete.fuente().rotulo().to_lowercase()) {
                nuevos.entry(clave).or_insert(viejo);
            }
        }
        self.pendientes = nuevos;
    }

    /// Programas pendientes: si ya los has cerrado, se actualizan sin preguntar; si siguen abiertos y ha pasado el
    /// tiempo pospuesto, aparece la ventanita.
    fn procesar_pendientes(&mut self) {
        // Lo que se haya ignorado en la ventana mientras esperaba ya no se actualiza.
        self.pendientes
            .retain(|_, p| !ignoradas::es_ignorada(&p.paquete));
        if self.pendientes.is_empty() {
            return;
        }
        let paquetes: Vec<Paquete> = self
            .pendientes
            .values()
            .map(|p| p.paquete.clone())
            .collect();
        let abiertas = abiertos::buscar(&paquetes, &|p| self.fallidos.contains(&p.clave()));
        let abiertos_ids: HashSet<usize> = abiertas.iter().map(|a| a.indice).collect();
        let cerrados: Vec<Paquete> = paquetes
            .iter()
            .enumerate()
            .filter(|(i, _)| !abiertos_ids.contains(i))
            .map(|(_, p)| p.clone())
            .collect();
        if !cerrados.is_empty() {
            // Solo se vuelve a abrir lo que pediste reiniciar hace poco; lo que cierras tú, se queda cerrado.
            let reabrir: Vec<String> = cerrados
                .iter()
                .filter_map(|p| self.pendientes.get(&p.clave()))
                .filter(|p| p.reabrir_hasta >= ahora())
                .flat_map(|p| p.reabrir.clone())
                .collect();
            self.actualizar_ya(cerrados, reabrir);
        }

        let toca: Vec<&Abierta> = abiertas
            .iter()
            .filter(|a| {
                self.pendientes
                    .get(&paquetes[a.indice].clave())
                    .is_some_and(|p| p.preguntar_despues <= ahora())
            })
            .collect();
        if toca.is_empty() || SALIR.load(Ordering::SeqCst) {
            return;
        }

        let preguntas = toca
            .iter()
            .map(|a| {
                let p = &paquetes[a.indice];
                dialogo::Pregunta {
                    nombre: p.nombre.clone(),
                    version: p.version.clone().unwrap_or_default(),
                    destino: p.destino().unwrap_or_default().to_owned(),
                    vinculados: a.vinculados.clone(),
                    el_mismo: a.el_mismo,
                }
            })
            .collect();
        let eleccion = dialogo::preguntar(preguntas);

        // Pospuestas: todas (si se ha elegido esperar) o las desmarcadas.
        let reiniciar: Vec<&Abierta> = toca
            .iter()
            .enumerate()
            .filter(|(i, _)| eleccion.posponer.is_none() && eleccion.marcadas.contains(i))
            .map(|(_, a)| *a)
            .collect();
        let pospuestas: Vec<&Abierta> = toca
            .iter()
            .copied()
            .filter(|a| !reiniciar.iter().any(|r| r.indice == a.indice))
            .collect();
        if !pospuestas.is_empty() {
            let espera = eleccion.posponer.unwrap_or(dialogo::DESMARCADAS);
            for a in &pospuestas {
                let p = &paquetes[a.indice];
                self.pendientes.insert(
                    p.clave(),
                    Pendiente::nuevo(p.clone(), ahora() + espera.as_secs() as i64),
                );
            }
            let nombres: Vec<&str> = pospuestas
                .iter()
                .map(|a| paquetes[a.indice].nombre.as_str())
                .collect();
            let minutos = espera.as_secs() / 60;
            registro::escribir(&tf!(
                "Pospuesto {}:{:02}: {}",
                "Postponed {}:{:02}: {}",
                minutos / 60,
                minutos % 60,
                nombres.join(", ")
            ));
        }
        if reiniciar.is_empty() {
            return;
        }

        // Reiniciar ahora: cerrar como con la X (y terminar las que se quedan junto al reloj), actualizar y reabrir.
        let descripciones: Vec<String> = reiniciar.iter().map(|a| a.descripcion()).collect();
        self.mostrar(&tf!(
            "Cerrando {}…",
            "Closing {}…",
            descripciones.join(", ")
        ));
        registro::escribir(&tf!(
            "Reiniciar para actualizar: {}",
            "Restart to update: {}",
            descripciones.join(", ")
        ));
        let siguen = abiertos::cerrar_para_actualizar(&reiniciar, Duration::from_secs(20));
        for &i in &siguen {
            let a = reiniciar[i];
            let p = &paquetes[a.indice];
            // Lo más probable es que hayas cancelado su pregunta al cerrar: una hora. Si lo cierras en la próxima media
            // hora (contestando a su pregunta), se actualiza y se vuelve a abrir.
            self.pendientes.insert(
                p.clave(),
                Pendiente {
                    paquete: p.clone(),
                    preguntar_despues: ahora() + 3600,
                    reabrir: a.reabrir.clone(),
                    reabrir_hasta: ahora() + 30 * 60,
                },
            );
            registro::escribir(&tf!(
                "{} no se ha cerrado (sigue con una ventana abierta): se volverá a preguntar en 1 \
                 hora",
                "{} did not close (it still has a window open): will ask again in 1 hour",
                p.nombre
            ));
            canal::avisar(
                &tf!("{} no se ha cerrado", "{} did not close", p.nombre),
                t!(
                    "Sigue abierto (quizá cancelaste su aviso al cerrar). Se actualizará cuando \
                     lo cierres tú, o se volverá a preguntar en 1 hora.",
                    "It is still open (perhaps you canceled its prompt when closing). It will be \
                     updated when you close it, or you will be asked again in 1 hour."
                ),
                false,
            );
        }
        let cerradas: Vec<&Abierta> = reiniciar
            .iter()
            .enumerate()
            .filter(|(i, _)| !siguen.contains(i))
            .map(|(_, a)| *a)
            .collect();
        if !cerradas.is_empty() {
            let reabrir = cerradas.iter().flat_map(|a| a.reabrir.clone()).collect();
            self.actualizar_ya(
                cerradas
                    .iter()
                    .map(|a| paquetes[a.indice].clone())
                    .collect(),
                reabrir,
            );
        }
        self.en_reposo();
    }

    /// Si un programa ha fallado porque otros tienen abiertos sus archivos (OBS con Slack u Ollama), queda pendiente
    /// para que la ventanita pregunte enseguida si cerrarlos.
    fn encolar_bloqueados_por_otros(&mut self, intentados: &[Paquete]) {
        let fallidos_ahora: Vec<Paquete> = intentados
            .iter()
            .filter(|p| self.fallidos.contains(&p.clave()))
            .cloned()
            .collect();
        if fallidos_ahora.is_empty() {
            return;
        }
        for a in abiertos::buscar(&fallidos_ahora, &|_| true)
            .iter()
            .filter(|a| !a.vinculados.is_empty())
        {
            let p = &fallidos_ahora[a.indice];
            self.pendientes
                .entry(p.clave())
                .or_insert_with(|| Pendiente::nuevo(p.clone(), ahora()));
            registro::escribir(&tf!(
                "{} no se ha podido actualizar porque {} usan sus archivos: se pregunta si \
                 cerrarlos",
                "{} could not be updated because {} are using its files: asking whether to close \
                 them",
                p.nombre,
                a.vinculados.join(", ")
            ));
        }
    }

    fn actualizar_ya(&mut self, mut paquetes: Vec<Paquete>, reabrir: Vec<String>) {
        let bloqueo = Bloqueo::esperar();
        let mut fallos =
            catalogo::actualizar(&mut paquetes, None, sin_ayudante(), &|t| canal::estado(t));
        drop(bloqueo);
        for p in &paquetes {
            self.pendientes.remove(&p.clave());
        }
        for objetivo in &reabrir {
            if let Some(error) = abiertos::reabrir(objetivo) {
                fallos.push(error);
            }
        }
        self.informar(&paquetes, &fallos);
        self.en_reposo();
    }

    // ------------------------------------------------------------------ WinGestor

    /// Una vez al día: ¿hay una versión nueva de WinGestor en GitHub? Si la autoactualización está activada se instala
    /// sola, salvo que la ventana principal esté abierta (no se te cierra mientras la usas).
    fn buscar_app(&mut self, manual: bool) {
        self.siguiente_app = ahora() + 86_400;
        self.app_nueva = app::buscar();
        self.estado.app_nueva = self.app_nueva.as_ref().map(|v| v.version.clone());
        let Some(nueva) = self.app_nueva.clone() else {
            if manual {
                canal::avisar(
                    t!("WinGestor está al día", "WinGestor is up to date"),
                    &if app::repositorio().is_none() {
                        t!(
                            "Este WinGestor no tiene configurado un repositorio de GitHub para \
                             buscar versiones.",
                            "This copy of WinGestor has no GitHub repository configured to check \
                             for versions."
                        )
                        .to_owned()
                    } else {
                        tf!(
                            "Tienes la última versión ({}).",
                            "You have the latest version ({}).",
                            util::VERSION
                        )
                    },
                    false,
                );
            }
            return;
        };
        let ventana_abierta = ventana_principal_abierta();
        if !self.ajustes.auto_update_app || ventana_abierta {
            if self.estado.anotar_aviso(&format!("app|{}", nueva.version)) || manual {
                canal::avisar(
                    &tf!(
                        "WinGestor {} disponible",
                        "WinGestor {} available",
                        nueva.version
                    ),
                    if ventana_abierta && self.ajustes.auto_update_app {
                        t!(
                            "Se instalará cuando cierres la ventana de WinGestor (o pulsa \
                             «Actualizar» en ella).",
                            "It will be installed when you close the WinGestor window (or click \
                             “Update WinGestor” in it)."
                        )
                    } else {
                        t!(
                            "Instálalo desde el menú de este icono.",
                            "Install it from this icon's menu."
                        )
                    },
                    false,
                );
            }
            if ventana_abierta {
                self.siguiente_app = ahora() + 15 * 60;
            }
            return;
        }
        self.instalar_app(&nueva);
    }

    /// "Instalar WinGestor x.y.z" del menú: la versión ya encontrada (se vuelve a buscar, por si ha cambiado).
    fn instalar_encontrada(&mut self) {
        if self.app_nueva.is_none() {
            self.app_nueva = app::buscar();
        }
        self.estado.app_nueva = self.app_nueva.as_ref().map(|v| v.version.clone());
        match self.app_nueva.clone() {
            Some(v) => self.instalar_app(&v),
            None => canal::avisar(
                t!("WinGestor está al día", "WinGestor is up to date"),
                &tf!(
                    "Tienes la última versión ({}).",
                    "You have the latest version ({}).",
                    util::VERSION
                ),
                false,
            ),
        }
    }

    fn instalar_app(&mut self, v: &app::Version) {
        // Si hay otra instalación en marcha (p. ej. la del servicio), se deja para dentro de un rato.
        if app::instalador_ocupado() {
            self.siguiente_app = ahora() + 15 * 60;
            registro::escribir(&tf!(
                "WinGestor {} se instalará cuando termine otra instalación que está en marcha",
                "WinGestor {} will be installed when another installation in progress finishes",
                v.version
            ));
            if self.estado.anotar_aviso(&format!("app-espera|{}", v.version)) {
                canal::avisar(
                    &tf!(
                        "WinGestor {} disponible",
                        "WinGestor {} available",
                        v.version
                    ),
                    t!(
                        "Se instalará en unos minutos, cuando termine otra instalación.",
                        "It will be installed in a few minutes, when another installation finishes."
                    ),
                    false,
                );
            }
            return;
        }
        // Con el bloqueo tomado, la ventana no puede empezar a actualizar mientras se reinstala WinGestor. Se suelta al
        // salir del proceso.
        let Some(bloqueo) = Bloqueo::intentar() else {
            self.siguiente_app = ahora() + 15 * 60;
            return;
        };
        canal::avisar(
            &tf!(
                "Actualizando WinGestor a {}",
                "Updating WinGestor to {}",
                v.version
            ),
            t!(
                "El icono desaparecerá un momento mientras se instala.",
                "The icon will disappear for a moment while it installs."
            ),
            false,
        );
        match app::instalar(v, false, &|t| canal::estado(t)) {
            Ok(()) => {
                self.estado.app_nueva = None;
                std::mem::forget(bloqueo);
                // msiexec tiene que sustituir este .exe: se sale ya, y el icono no lanza otra comprobación entretanto.
                self.siguiente_completa = self.siguiente_completa.max(ahora() + 15 * 60);
                SALIR.store(true, Ordering::SeqCst);
            }
            Err(e) => {
                registro::escribir(&tf!(
                    "No se pudo actualizar WinGestor: {e}",
                    "Could not update WinGestor: {e}"
                ));
                canal::avisar(
                    t!(
                        "No se pudo actualizar WinGestor",
                        "Could not update WinGestor"
                    ),
                    &e,
                    true,
                );
            }
        }
    }

    // ------------------------------------------------------------------ Avisos

    fn informar(&mut self, intentados: &[Paquete], fallos: &[String]) {
        // Los fallos empiezan por el nombre del paquete (o del entorno de Python, si falla el bloque entero).
        let falla = |p: &Paquete| {
            fallos.iter().any(|f| {
                f.starts_with(&format!("{} ", p.nombre))
                    || p.editor
                        .as_deref()
                        .is_some_and(|e| !e.is_empty() && f.starts_with(&format!("{e} (")))
            })
        };
        let bien: Vec<&Paquete> = intentados.iter().filter(|p| !falla(p)).collect();
        for p in &bien {
            self.fallidos.remove(&p.clave());
            registro::escribir(&tf!(
                "Actualizado {} {} {} → {}",
                "Updated {} {} {} → {}",
                p.fuente().rotulo(),
                p.nombre,
                p.version.as_deref().unwrap_or_default(),
                p.destino().unwrap_or_default()
            ));
        }
        for p in intentados
            .iter()
            .filter(|p| falla(p) && matches!(p.fuente(), Fuente::Winget | Fuente::Registro))
        {
            self.fallidos.insert(p.clave());
        }
        guardar_fallidos(&self.fallidos);
        for f in fallos {
            registro::escribir(&tf!("Fallo: {f}", "Failed: {f}"));
        }
        if !bien.is_empty() {
            let mut nombres = bien
                .iter()
                .take(6)
                .map(|p| p.nombre.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            if bien.len() > 6 {
                nombres.push_str(&tf!(" y {} más", " and {} more", bien.len() - 6));
            }
            let s = if bien.len() > 1 { "s" } else { "" };
            canal::avisar(
                &tf!(
                    "Actualizado{s} {} elemento{s}",
                    "Updated {} item{s}",
                    bien.len()
                ),
                &nombres,
                false,
            );
        }
        let nuevos: Vec<&String> = fallos
            .iter()
            .filter(|f| self.estado.anotar_aviso(&format!("fallo|{f}")))
            .collect();
        if !nuevos.is_empty() {
            let lista = nuevos
                .iter()
                .take(3)
                .map(|f| f.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            canal::avisar(
                t!("Algunas actualizaciones han fallado", "Some updates failed"),
                &tf!(
                    "{lista}\n(detalles en el registro)",
                    "{lista}\n(details in the log)"
                ),
                true,
            );
        }
    }

    /// Lo que no se aplica solo (p. ej. versiones mayores): se avisa una vez para revisarlo.
    fn avisar_revision(&mut self, revisar: &[&Paquete]) {
        if revisar.is_empty() {
            return;
        }
        let mut claves: Vec<String> = revisar
            .iter()
            .map(|p| format!("{}={}", p.clave(), p.destino().unwrap_or_default()))
            .collect();
        claves.sort();
        if !self
            .estado
            .anotar_aviso(&format!("revisar|{}", claves.join(",")))
        {
            return;
        }
        let lista: Vec<String> = revisar
            .iter()
            .take(5)
            .map(|p| format!("{} {}", p.nombre, p.destino().unwrap_or_default()))
            .collect();
        canal::avisar(
            &tf!(
                "{} actualización(es) para revisar",
                "{} update(s) to review",
                revisar.len()
            ),
            &tf!(
                "{}. Pulsa aquí para abrir WinGestor.",
                "{}. Click here to open WinGestor.",
                lista.join(", ")
            ),
            false,
        );
    }

    /// Lo que muestra el icono mientras se trabaja (no se guarda: es pasajero).
    fn mostrar(&self, texto: &str) {
        canal::estado(texto);
    }

    /// Estado tras terminar un trabajo: se muestra y se guarda para el icono.
    fn en_reposo(&mut self) {
        let texto = if self.pendientes.is_empty() {
            t!("Todo al día", "Everything is up to date").to_owned()
        } else {
            tf!(
                "{} programa(s) abierto(s) esperando para actualizarse",
                "{} open program(s) waiting to be updated",
                self.pendientes.len()
            )
        };
        self.mostrar(&texto);
        self.estado.estado = Some(texto);
    }

    fn guardar(&mut self) {
        self.estado.siguiente_comprobacion = Some(self.siguiente_completa);
        self.estado.siguiente_app = Some(self.siguiente_app);
        self.estado.guardar();
    }
}

/// Lo que se dice de los programas de todo el equipo cuando no hay servicio (no debería llegar a usarse: se apartan
/// antes).
fn sin_ayudante() -> &'static str {
    t!(
        "se actualizará al abrir WinGestor",
        "it will be updated when you open WinGestor"
    )
}

fn necesita_admin(p: &Paquete) -> bool {
    p.fuente() == Fuente::Winget && p.equipo != Some(false) && p.dato.as_deref() == Some("winget")
}

/// ¿Está abierta la ventana principal de WinGestor (WinGestor.exe de esta carpeta con una ventana visible)?
fn ventana_principal_abierta() -> bool {
    abiertos::con_ventana(&util::carpeta_programa().join("WinGestor.exe"))
}

fn archivo_fallidos() -> std::path::PathBuf {
    util::carpeta_datos().join("fallos-recientes.json")
}

fn cargar_fallidos() -> HashSet<String> {
    std::fs::read_to_string(archivo_fallidos())
        .ok()
        .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default()
}

fn guardar_fallidos(fallidos: &HashSet<String>) {
    let mut lista: Vec<&String> = fallidos.iter().collect();
    lista.sort();
    if let Ok(texto) = serde_json::to_string(&lista) {
        let _ = std::fs::write(archivo_fallidos(), texto);
    }
}

/// Recibe "salir" del icono aunque la comprobación esté ocupada: si no está aplicando nada, sale enseguida; si está
/// instalando, al terminar. Si la ventanita está abierta, se cierra (cuenta como posponer).
pub fn salir_pedido() {
    SALIR.store(true, Ordering::SeqCst);
    dialogo::CERRAR.store(true, Ordering::SeqCst);
    if !TRABAJANDO.load(Ordering::SeqCst) {
        std::process::exit(0);
    }
}

/// Mutex con nombre: una sola comprobación por sesión.
struct Unica(windows_sys::Win32::Foundation::HANDLE);

impl Unica {
    fn tomar() -> Option<Self> {
        use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
        use windows_sys::Win32::System::Threading::CreateMutexW;
        // SAFETY: nombre terminado en cero; el handle se cierra al soltar Unica.
        unsafe {
            let h = CreateMutexW(
                std::ptr::null(),
                1,
                util::ancho(r"Local\WinGestor.Comprobacion").as_ptr(),
            );
            if h.is_null() || GetLastError() == ERROR_ALREADY_EXISTS {
                if !h.is_null() {
                    windows_sys::Win32::Foundation::CloseHandle(h);
                }
                return None;
            }
            Some(Self(h))
        }
    }
}

impl Drop for Unica {
    fn drop(&mut self) {
        // SAFETY: handle propio.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}
