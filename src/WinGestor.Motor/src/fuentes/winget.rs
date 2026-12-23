//! Paquetes que winget reconoce de sus repositorios (winget y msstore), con el módulo oficial de PowerShell
//! Microsoft.WinGet.Client: datos estructurados e independientes del idioma.

use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::modelo::{Fuente, Paquete, Seguridad, version};
use crate::procesos;
use crate::{servicio, versiones};

fn sin_modulo() -> String {
    format!(
        "{} Install-PSResource Microsoft.WinGet.Client -Scope CurrentUser",
        t!(
            "Falta el módulo de PowerShell Microsoft.WinGet.Client. Instálalo con:",
            "The PowerShell module Microsoft.WinGet.Client is missing. Install it with:"
        )
    )
}

/// WinGestor en el catálogo de winget. No se gestiona a sí mismo desde la lista: se actualiza con `app.rs`, que
/// vuelve a abrir lo que estaba abierto.
const PROPIO: &str = "umbralcero.WinGestor";

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Elemento {
    name: String,
    id: String,
    version: Option<String>,
    source: String,
    update: Option<String>,
}

pub fn cargar() -> Result<Vec<Paquete>, String> {
    // Los paquetes sin Source son programas que winget ve pero no sabe gestionar: de esos se encargan las fuentes
    // Registro y Microsoft Store.
    const SCRIPT: &str = r#"
if (-not (Get-Module -ListAvailable Microsoft.WinGet.Client)) { Write-Output 'NO_MODULE'; exit }
Import-Module Microsoft.WinGet.Client
$items = foreach ($p in Get-WinGetPackage) {
    if (-not $p.Source) { continue }
    [pscustomobject]@{
        Name    = $p.Name
        Id      = $p.Id
        Version = [string]$p.InstalledVersion
        Source  = $p.Source
        Update  = if ($p.IsUpdateAvailable) { [string]$p.AvailableVersions[0] } else { $null }
    }
}
ConvertTo-Json -InputObject @($items) -Compress
"#;
    let salida = procesos::powershell(SCRIPT, procesos::CONSULTA)?;
    if salida.salida.trim() == "NO_MODULE" {
        return Err(sin_modulo());
    }
    if !salida.exito() {
        return Err(salida.resumen_error());
    }
    leer(&salida.salida)
}

fn leer(json: &str) -> Result<Vec<Paquete>, String> {
    let elementos: Vec<Elemento> = serde_json::from_str(json.trim()).map_err(|e| {
        tf!(
            "respuesta inesperada de winget: {e}",
            "unexpected response from winget: {e}"
        )
    })?;
    Ok(elementos
        .into_iter()
        .filter(|e| !e.id.eq_ignore_ascii_case(PROPIO))
        .map(|e| {
            let version = e.version.filter(|v| !v.is_empty());
            let mayor = version::es_mayor_programa(version.as_deref(), e.update.as_deref());
            Paquete {
                nombre: e.name,
                id: Some(e.id),
                version,
                disponible: e.update.filter(|v| !v.is_empty()),
                fuente: Some(Fuente::Winget),
                dato: Some(e.source),
                desinstalable: true,
                actualizable: true,
                seguridad: if mayor {
                    Seguridad::Mayor
                } else {
                    Seguridad::Segura
                },
                nota: mayor.then(|| {
                    t!(
                        "Cambio de versión mayor: puede cambiar cómo funciona el programa.",
                        "Major version change: the program may work differently."
                    )
                    .to_owned()
                }),
                ..Default::default()
            }
        })
        .collect())
}

// ---------------------------------------------------------------- Actualizar

/// Quien puede actualizar con permisos de administrador además del servicio: el ayudante de la ventana (un único
/// aviso de UAC al abrirla). La comprobación en segundo plano no tiene ninguno: nunca lanza UAC.
pub trait Elevado: Sync {
    fn actualizar(&self, id: &str, origen: &str) -> Result<(), String>;
    fn instalar_version(&self, id: &str, origen: &str, version: &str) -> Result<(), String>;
}

/// Actualiza un programa por su Id (lo que hace el ayudante con permisos).
pub fn actualizar_id(id: &str, origen: &str) -> Result<(), String> {
    orden_winget("Update-WinGetPackage", id, origen, "", "")
}

pub fn desinstalar(id: &str, origen: &str) -> Result<(), String> {
    orden_winget("Uninstall-WinGetPackage", id, origen, "", "")
}

/// Instala un programa nuevo (pestaña «Buscar e instalar»).
pub fn instalar(id: &str, origen: &str) -> Result<(), String> {
    orden_winget("Install-WinGetPackage", id, origen, "", "")
}

/// Un paquete encontrado al buscar en los repositorios de winget.
#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "PascalCase")]
pub struct Encontrado {
    pub name: String,
    pub id: String,
    pub version: Option<String>,
    pub source: String,
}

/// Busca en los repositorios de winget por nombre, Id o etiqueta (como mucho 100 resultados).
pub fn buscar(texto: &str) -> Result<Vec<Encontrado>, String> {
    let script = format!(
        "{}\n$items = Find-WinGetPackage -Query {} | Select-Object -First 100 |\n    \
         ForEach-Object {{ [pscustomobject]@{{ Name = $_.Name; Id = $_.Id; Version = [string]$_.Version; \
         Source = $_.Source }} }}\nConvertTo-Json -InputObject @($items) -Compress\n",
        importar_modulo(),
        procesos::ps_comillas(texto)
    );
    let salida = procesos::powershell(&script, procesos::CONSULTA)?;
    if !salida.exito() {
        return Err(salida.resumen_error());
    }
    serde_json::from_str(salida.salida.trim()).map_err(|e| {
        tf!(
            "respuesta inesperada de winget: {e}",
            "unexpected response from winget: {e}"
        )
    })
}

/// Con permisos de administrador se usa la copia del módulo de winget instalada para todos los usuarios, en Program
/// Files: así funciona aunque el proceso corra con otra cuenta (ADMIN_xxx) y no se carga como administrador código que
/// el usuario puede modificar.
static MODULO_DE_EQUIPO: AtomicBool = AtomicBool::new(false);

fn importar_modulo() -> &'static str {
    if MODULO_DE_EQUIPO.load(Ordering::SeqCst) {
        "Import-Module (Join-Path $env:ProgramFiles 'PowerShell\\Modules\\Microsoft.WinGet.Client')"
    } else {
        "Import-Module Microsoft.WinGet.Client"
    }
}

/// Con permisos de administrador: instala el módulo de winget para todos los usuarios si falta y pasa a usar esa
/// copia. Devuelve el error, o None si está listo.
pub fn usar_modulo_de_equipo() -> Option<String> {
    const SCRIPT: &str = r#"
$ruta = Join-Path $env:ProgramFiles 'PowerShell\Modules\Microsoft.WinGet.Client'
if (-not (Test-Path $ruta)) {
    Install-PSResource Microsoft.WinGet.Client -Repository PSGallery -Scope AllUsers -TrustRepository -ErrorAction Stop
}
Import-Module $ruta
'OK'
"#;
    match procesos::powershell(SCRIPT, procesos::INSTALACION) {
        Ok(s) if s.exito() => {
            MODULO_DE_EQUIPO.store(true, Ordering::SeqCst);
            None
        }
        Ok(s) => Some(tf!(
            "no se pudo preparar el módulo de winget para administradores: {}",
            "could not prepare the winget module for administrators: {}",
            s.resumen_error()
        )),
        Err(e) => Some(tf!(
            "no se pudo preparar el módulo de winget para administradores: {e}",
            "could not prepare the winget module for administrators: {e}"
        )),
    }
}

/// Los programas instalados para todo el equipo necesitan administrador, y WinGestor no provoca avisos de UAC al
/// actualizar. Por eso nunca se actualizan directamente:
///  - si está instalado, a través del servicio de WinGestor, sin ningún aviso;
///  - en la ventana, a través del ayudante con permisos (`elevado`);
///  - si ninguno está disponible, no se actualizan y se explica por qué.
///
/// Los programas instalados solo para el usuario se actualizan aquí, sin permisos. Devuelve los fallos
/// ("nombre (motivo)").
pub fn actualizar(
    paquetes: &mut [Paquete],
    elevado: Option<&dyn Elevado>,
    sin_elevado: &str,
    progreso: &dyn Fn(&str),
) -> Vec<String> {
    // Sin dato del registro (equipo desconocido) se asume equipo: es lo habitual en winget.
    let de_equipo = |p: &Paquete| p.equipo != Some(false) && p.dato.as_deref() == Some("winget");
    let hay_equipo = paquetes.iter().any(de_equipo);
    let usar_servicio = hay_equipo && servicio::disponible();
    let usar_elevado = hay_equipo && !usar_servicio && elevado.is_some();

    let mut orden: Vec<usize> = (0..paquetes.len())
        .filter(|&i| !de_equipo(&paquetes[i]))
        .collect();
    if usar_servicio || usar_elevado {
        orden.extend((0..paquetes.len()).filter(|&i| de_equipo(&paquetes[i])));
    }
    let total = paquetes.len();
    let mut fallos = Vec::new();
    for (n, i) in orden.into_iter().enumerate() {
        let admin = (usar_servicio || usar_elevado) && de_equipo(&paquetes[i]);
        let p = &mut paquetes[i];
        let como = match (admin, usar_servicio) {
            (false, _) => "…",
            (true, true) => t!(
                " (con el servicio de WinGestor)…",
                " (with the WinGestor service)…"
            ),
            (true, false) => t!(
                " (con permisos de administrador)…",
                " (with administrator permission)…"
            ),
        };
        progreso(&tf!(
            "winget: actualizando {}/{total}: {} {} → {}{como}",
            "winget: updating {}/{total}: {} {} → {}{como}",
            n + 1,
            p.nombre,
            p.version.as_deref().unwrap_or_default(),
            p.destino().unwrap_or_default()
        ));
        let id = p.id.clone().unwrap_or_default();
        let origen = p.dato.clone().unwrap_or_default();
        let resultado = if admin && usar_servicio {
            match servicio::actualizar(&id) {
                // SYSTEM no lo ve: está instalado solo para el usuario. Se actualiza aquí, sin permisos.
                Err(e) if e == servicio::ERROR_NO_INSTALADO => {
                    p.equipo = Some(false);
                    orden_winget("Update-WinGetPackage", &id, &origen, "", "")
                }
                otro => otro,
            }
        } else if admin {
            elevado.map_or(Ok(()), |e| e.actualizar(&id, &origen))
        } else {
            orden_winget("Update-WinGetPackage", &id, &origen, "", "")
        };
        match resultado {
            Ok(()) => versiones::anotar(p), // Para poder volver a ella si la nueva da problemas.
            Err(e) => fallos.push(format!("{} ({e})", p.nombre)),
        }
    }

    if hay_equipo && !usar_servicio && !usar_elevado {
        // Sin servicio ni ayudante: no se actualizan, para no lanzar un aviso de UAC por cada programa.
        fallos.extend(paquetes.iter().filter(|p| de_equipo(p)).map(|p| {
            tf!(
                "{} (instalado para todo el equipo: necesita permisos de administrador y \
                 {sin_elevado})",
                "{} (installed for all users: administrator permission is needed and \
                 {sin_elevado})",
                p.nombre
            )
        }));
    }
    fallos
}

/// Vuelve a una versión anterior de un programa que ya está instalado (nunca instala uno nuevo: así el ayudante con
/// permisos no puede usarse para instalar otra cosa).
pub fn instalar_version(id: &str, origen: &str, version: &str) -> Result<(), String> {
    let valida = !version.is_empty()
        && version.len() <= 64
        && version
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".+_-".contains(c));
    if !valida {
        return Err(t!("versión no válida", "invalid version").to_owned());
    }
    orden_winget(
        "Install-WinGetPackage",
        id,
        origen,
        &format!("-Version {} -Force", procesos::ps_comillas(version)),
        &format!(
            "if (-not (Get-WinGetPackage -Id {} -MatchOption Equals)) {{ throw '{}' }}",
            procesos::ps_comillas(id),
            t!("no está instalado", "it is not installed")
        ),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ResultadoOrden {
    status: String,
    #[serde(rename = "HResult")]
    h_result: i64,
    installer_error_code: Option<i64>,
}

/// Código de winget cuando el instalador termina con error.
const INSTALADOR_FALLO: i64 = 0x8A15_0006_u32 as i32 as i64;

fn orden_winget(
    orden: &str,
    id: &str,
    origen: &str,
    extra: &str,
    antes: &str,
) -> Result<(), String> {
    let script = format!(
        "{}\n{antes}\n\
         $r = {orden} -Id {} -Source {} -MatchOption Equals -Mode Silent {extra}\n\
         [pscustomobject]@{{\n    Status = [string]$r.Status\n    \
         HResult = if ($r.ExtendedErrorCode) {{ $r.ExtendedErrorCode.HResult }} else {{ 0 }}\n    \
         InstallerErrorCode = $r.InstallerErrorCode\n}} | ConvertTo-Json -Compress\n",
        importar_modulo(),
        procesos::ps_comillas(id),
        procesos::ps_comillas(origen)
    );
    let salida = procesos::powershell(&script, procesos::INSTALACION)?;
    if !salida.exito() {
        return Err(salida.resumen_error());
    }
    let r: ResultadoOrden = serde_json::from_str(salida.salida.trim()).map_err(|e| {
        tf!(
            "respuesta inesperada de winget: {e}",
            "unexpected response from winget: {e}"
        )
    })?;
    if r.status == "Ok" {
        Ok(())
    } else {
        Err(describir_error(&r))
    }
}

/// Explicación del fallo en el idioma de Windows, usando la tabla de errores del propio winget.
fn describir_error(r: &ResultadoOrden) -> String {
    if r.h_result == 0 {
        return format!("winget: {}", r.status);
    }
    let codigo = format!("0x{:08X}", r.h_result as i32 as u32);
    if r.h_result == INSTALADOR_FALLO {
        return tf!(
            "el instalador terminó con el código {}. Suele pasar cuando el programa está abierto \
             o si se rechaza el aviso de permisos de Windows ({codigo})",
            "the installer exited with code {}. This usually happens when the program is open or \
             the Windows permission prompt is declined ({codigo})",
            r.installer_error_code
                .map_or_else(String::new, |c| c.to_string())
        );
    }
    // "winget error 0x8A150101" → "0x8a150101 : NOMBRE_INTERNO" y la descripción en la línea siguiente.
    let descripcion = procesos::probar("winget.exe", &["error", &codigo]).and_then(|s| {
        s.salida
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .nth(1)
            .map(|l| l.trim_end_matches('.').to_owned())
    });
    match descripcion {
        Some(d) => format!("{d} ({codigo})"),
        None => format!("winget: {} ({codigo})", r.status),
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn lee_la_lista() {
        let p = leer(r#"[{"Name":"Git","Id":"Git.Git","Version":"2.40","Source":"winget","Update":"2.41"},
                         {"Name":"OBS","Id":"OBSProject.OBSStudio","Version":"30.1","Source":"winget","Update":"31.0"},
                         {"Name":"X","Id":"X","Version":"1","Source":"msstore","Update":null}]"#)
            .unwrap();
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].seguridad, Seguridad::Segura);
        assert_eq!(p[1].seguridad, Seguridad::Mayor);
        assert!(!p[2].tiene_actualizacion());
        assert_eq!(p[2].dato.as_deref(), Some("msstore"));
    }

    #[test]
    fn no_se_gestiona_a_si_mismo() {
        let p = leer(r#"[{"Name":"WinGestor","Id":"umbralcero.WinGestor","Version":"1.0.0","Source":"winget","Update":"9.0.0"},
                         {"Name":"Git","Id":"Git.Git","Version":"2.40","Source":"winget","Update":"2.41"}]"#)
            .unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].nombre, "Git");
    }
}
