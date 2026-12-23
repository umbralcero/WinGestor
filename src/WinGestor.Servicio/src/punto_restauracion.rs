//! Punto de restauración de Windows antes de actualizar programas de todo el equipo (como mucho uno al día;
//! Windows tampoco deja crear más). Si un instalador rompe algo serio, se puede volver atrás desde "Restaurar
//! sistema". Si la Protección del sistema está desactivada, no se activa (es un ajuste del usuario): solo se
//! anota. El script es fijo: nada de lo que llega por la tubería entra en él.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio_util::sync::CancellationToken;

use crate::{procesos, registro, sistema};

const UN_DIA: u64 = 24 * 60 * 60;

fn ahora() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub async fn crear_si_toca(cancelar: &CancellationToken) {
    // Segundos desde 1970 (UTC) de la última vez que se intentó.
    let marca = registro::carpeta().join("ultimo-punto-restauracion.txt");
    let ultimo = std::fs::read_to_string(&marca).ok().and_then(|t| t.trim().parse::<u64>().ok());
    if ultimo.is_some_and(|u| ahora().saturating_sub(u) < UN_DIA) {
        return;
    }

    let powershell = sistema::programa_del_sistema(r"WindowsPowerShell\v1.0\powershell.exe");
    let resultado = procesos::ejecutar(
        &powershell,
        &[
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            t!(
                "Checkpoint-Computer -Description 'WinGestor: antes de actualizar programas' \
                 -RestorePointType APPLICATION_INSTALL -ErrorAction Stop",
                "Checkpoint-Computer -Description 'WinGestor: before updating programs' \
                 -RestorePointType APPLICATION_INSTALL -ErrorAction Stop"
            ),
        ],
        None,
        None,
        Duration::from_secs(5 * 60),
        cancelar,
    )
    .await;
    if cancelar.is_cancelled() {
        return;
    }

    // Se anota aunque falle (p. ej. Protección del sistema desactivada), para no reintentarlo antes de cada programa.
    let _ = std::fs::write(&marca, ahora().to_string());
    registro::escribir(&match resultado {
        Ok(s) if s.codigo == 0 => t!(
            "Punto de restauración creado antes de actualizar",
            "Restore point created before updating"
        ).to_owned(),
        Ok(s) => tf!(
            "No se pudo crear el punto de restauración (¿Protección del sistema desactivada?): {}",
            "Could not create the restore point (is System Protection turned off?): {}",
            recortar(s.errores.trim())
        ),
        Err(e) => tf!("No se pudo crear el punto de restauración: {e}", "Could not create the restore point: {e}"),
    });
}

fn recortar(texto: &str) -> String {
    match texto.char_indices().nth(300) {
        Some((corte, _)) => format!("{}…", &texto[..corte]),
        None => texto.to_owned(),
    }
}
