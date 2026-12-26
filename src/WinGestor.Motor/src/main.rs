//! WinGestor.Motor.exe: busca y aplica las actualizaciones de todas las fuentes. Sin ventana propia (los diálogos
//! que necesita los crea él mismo).
//!
//! `--comprobar [--completa] [--app] [--buscar-version | --instalar-version]`: la comprobación del agente (la lanza el
//! icono junto al reloj).
//!
//! `--ventana <tubería>`: el motor de la ventana de WinGestor (ver `ventana.rs`). `--ayudante <pid> <tubería> <sid>`:
//! el ayudante con permisos de administrador de esa ventana (ver `ayudante.rs`).
//!
//! Pruebas en desarrollo (no cambian nada):
//! - `--probar-lista salida.txt`: estado de cada actualización.
//! - `--probar-abiertos salida.txt [paquete] [--aviso]`: programas abiertos que impedirían actualizar (con `--aviso`,
//!   muestra la ventanita y anota lo elegido, sin cerrar nada).
//! - `--probar-ventana salida.json`: la lista completa tal como se manda a la ventana.
//! - `--probar-dialogo salida.txt [n]`: la ventanita con n aplicaciones de ejemplo.
//! - `--probar-ia salida.txt <ClaudeCode|Anthropic|OpenAiCompatible> [modelo] [paquete]`: revisa con la IA (sin
//!   guardar nada) las actualizaciones, o solo las de ese paquete, y anota los datos que se le pasan.

#![windows_subsystem = "windows"]

// El primero: los demás usan sus macros.
#[macro_use]
mod idioma;
mod abiertos;
mod ajustes;
mod app;
mod ayudante;
mod bloqueo;
mod canal;
mod carpetas;
mod catalogo;
mod claves;
mod comprobacion;
mod dialogo;
mod estado;
mod fuentes;
mod fusion;
mod http;
mod ia;
mod ignoradas;
mod instalar_servicio;
mod lista;
mod modelo;
mod ocupado;
mod osv;
mod procesos;
mod registro;
mod requisitos;
mod servicio;
mod tuberia;
mod util;
mod ventana;
mod versiones;

use std::fmt::Write as _;

fn main() {
    registro::anotar_fallos();
    idioma::fijar(ajustes::Ajustes::cargar().language.as_deref());
    procesos::refrescar_path();
    // WinRT (lista de apps de la Store).
    // SAFETY: se inicializa una vez, al principio, en el hilo principal.
    unsafe {
        let _ = windows::Win32::System::WinRT::RoInitialize(
            windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
        );
    }

    let argumentos: Vec<String> = std::env::args().skip(1).collect();
    let codigo = match argumentos.as_slice() {
        [orden, resto @ ..] if orden == "--comprobar" => comprobacion::ejecutar(resto),
        [orden, tuberia] if orden == "--ventana" => ventana::servir(tuberia),
        [orden, resto @ ..] if orden == "--ayudante" => ayudante::servir(resto),
        [orden] if orden == "--instalar-servicio" => instalar_servicio::ejecutar(),
        [orden, salida, ..] if orden == "--probar-lista" => probar_lista(salida),
        [orden, salida] if orden == "--probar-ventana" => ventana::probar(salida),
        [orden, salida, resto @ ..] if orden == "--probar-abiertos" => {
            probar_abiertos(salida, resto)
        }
        [orden, salida, resto @ ..] if orden == "--probar-dialogo" => probar_dialogo(
            salida,
            resto.first().and_then(|n| n.parse().ok()).unwrap_or(1),
        ),
        [orden, salida, proveedor, resto @ ..] if orden == "--probar-ia" => {
            probar_ia(salida, proveedor, resto)
        }
        _ => {
            registro::escribir(&format!(
                "WinGestor.Motor: argumentos no válidos: {argumentos:?}"
            ));
            2
        }
    };
    std::process::exit(codigo);
}

/// Revisión con IA sin guardar nada.
fn probar_ia(salida: &str, proveedor: &str, resto: &[String]) -> i32 {
    let mut config = ajustes::Ajustes::cargar().ai;
    match serde_json::from_value(serde_json::Value::String(proveedor.to_owned())) {
        Ok(p) => config.provider = p,
        Err(e) => {
            let _ = std::fs::write(salida, format!("proveedor no válido: {e}"));
            return 2;
        }
    }
    config.model = resto.first().cloned().unwrap_or_default();
    config.program_model = None;
    let filtro = resto.get(1);

    let mut informe = String::new();
    let carga = catalogo::cargar_todo();
    let _ = writeln!(
        informe,
        "Carpetas de scripts: {}",
        ia::carpetas_de_scripts(&config, &carga.paquetes).join("; ")
    );
    let mut candidatas: Vec<modelo::Paquete> = carga
        .paquetes
        .iter()
        .filter(|p| ia::es_candidata(p, true))
        .filter(|p| filtro.is_none_or(|f| p.nombre.eq_ignore_ascii_case(f)))
        .cloned()
        .collect();
    for p in candidatas.iter().take(2) {
        let _ = writeln!(
            informe,
            "######## Datos para {}\n{}",
            p.nombre,
            ia::datos(p, &config)
        );
    }
    let registro_de_progreso = std::cell::RefCell::new(String::new());
    let opciones = ia::Opciones {
        maximo: 50,
        presupuesto: std::time::Duration::from_secs(2 * 3600),
        forzar: true,
        guardar: false,
        ignorar_limite: true,
    };
    let resultado = ia::revisar_con(
        &mut candidatas,
        &config,
        &|t| {
            let _ = writeln!(registro_de_progreso.borrow_mut(), "{t}");
        },
        &opciones,
        &|| false,
    );
    informe.push_str(&registro_de_progreso.into_inner());
    informe.push_str("######## Veredictos\n");
    for p in &candidatas {
        let _ = writeln!(
            informe,
            "{} {} → {} [{}]: {:?} — {}",
            p.nombre,
            p.version.as_deref().unwrap_or_default(),
            p.destino().unwrap_or_default(),
            p.editor.as_deref().unwrap_or_default(),
            p.veredicto,
            p.motivo_ia.as_deref().unwrap_or_default()
        );
    }
    let _ = writeln!(
        informe,
        "######## Errores\n{}",
        resultado.errores.join("\n")
    );
    let _ = std::fs::write(salida, informe);
    0
}

/// Estado de cada actualización.
fn probar_lista(salida: &str) -> i32 {
    let inicio = std::time::Instant::now();
    let carga = catalogo::cargar_todo();
    let mut paquetes: Vec<&modelo::Paquete> = carga
        .paquetes
        .iter()
        .filter(|p| p.tiene_actualizacion())
        .collect();
    paquetes
        .sort_by(|a, b| (a.fuente().nombre(), &a.nombre).cmp(&(b.fuente().nombre(), &b.nombre)));
    let mut informe = String::new();
    for p in paquetes {
        let _ = writeln!(
            informe,
            "{} | {} | {} → {} | {} | equipo: {} | {}",
            p.fuente().nombre(),
            p.nombre,
            p.version.as_deref().unwrap_or_default(),
            p.destino().unwrap_or_default(),
            p.texto_estado(),
            p.equipo
                .map_or("?".to_owned(), |e| if e { "True" } else { "False" }
                    .to_owned()),
            p.vulnerabilidades.join(",")
        );
    }
    for p in carga
        .paquetes
        .iter()
        .filter(|p| p.nombre.contains("Standard Notes") || p.nombre.contains("Ollama"))
    {
        let _ = writeln!(
            informe,
            "[ámbito] {} | {} | equipo: {}",
            p.fuente().nombre(),
            p.nombre,
            p.equipo
                .map_or("?".to_owned(), |e| if e { "True" } else { "False" }
                    .to_owned())
        );
    }
    let _ = writeln!(informe, "Errores: {}", carga.errores.join("; "));
    let _ = writeln!(
        informe,
        "Total: {} paquetes en {:.1} s",
        carga.paquetes.len(),
        inicio.elapsed().as_secs_f32()
    );
    match std::fs::write(salida, informe) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

/// Programas abiertos que impedirían actualizar (incluidos los vinculados por sus DLL). No cierra nada.
fn probar_abiertos(salida: &str, resto: &[String]) -> i32 {
    let aviso = resto.iter().any(|r| r == "--aviso");
    let filtro = resto.iter().find(|r| !r.starts_with("--"));
    let carga = catalogo::cargar_todo();
    let paquetes: Vec<modelo::Paquete> = carga
        .paquetes
        .into_iter()
        .filter(|p| match filtro {
            Some(f) => {
                util::buscar(&p.nombre, f).is_some()
                    || p.id
                        .as_deref()
                        .is_some_and(|i| util::buscar(i, f).is_some())
            }
            None => p.tiene_actualizacion(),
        })
        .collect();
    let inicio = std::time::Instant::now();
    let abiertas = abiertos::buscar(&paquetes, &|_| true);
    let mut informe = format!(
        "{} paquetes mirados en {:.1} s\n",
        paquetes.len(),
        inicio.elapsed().as_secs_f64()
    );
    for a in &abiertas {
        let _ = writeln!(
            informe,
            "{} | {} procesos | el mismo: {} | reabrir: {}",
            a.descripcion(),
            a.procesos.len(),
            a.el_mismo,
            a.reabrir.join(", ")
        );
    }
    if aviso && !abiertas.is_empty() {
        let preguntas = abiertas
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
        let _ = writeln!(informe, "Elegido: {:?}", dialogo::preguntar(preguntas));
    }
    i32::from(std::fs::write(salida, informe).is_err())
}

/// La ventanita con aplicaciones de ejemplo; anota lo elegido.
fn probar_dialogo(salida: &str, n: usize) -> i32 {
    let ejemplos = [
        ("Firefox", vec![], true),
        (
            "OBS Studio",
            vec!["Slack".to_owned(), "Ollama".to_owned()],
            false,
        ),
        ("Proton Drive", vec![], true),
    ];
    let preguntas = ejemplos
        .into_iter()
        .cycle()
        .take(n.max(1))
        .map(|(nombre, vinculados, el_mismo)| dialogo::Pregunta {
            nombre: nombre.to_owned(),
            version: "1.0".to_owned(),
            destino: "2.0".to_owned(),
            vinculados,
            el_mismo,
        })
        .collect();
    let eleccion = dialogo::preguntar(preguntas);
    i32::from(std::fs::write(salida, format!("{eleccion:?}\n")).is_err())
}
