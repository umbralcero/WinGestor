//! Módulos de PowerShell instalados desde PowerShell Gallery (Microsoft.Graph, ExchangeOnlineManagement…). Las
//! versiones nuevas se instalan junto a las antiguas, así que actualizar no rompe scripts que fijen versión.

use serde::Deserialize;

use crate::modelo::{Fuente, Paquete, Seguridad, version};
use crate::procesos::{self, Fallo};
use crate::util;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Modulo {
    name: String,
    version: String,
    update: Option<String>,
    author: Option<String>,
    location: Option<String>,
    all_users: bool,
}

pub fn cargar() -> Result<Vec<Paquete>, String> {
    // Solo la versión más alta de cada módulo. Find-PSResource en paralelo: uno a uno tarda más de 10 s.
    const SCRIPT: &str = r#"
$installed = @(Get-InstalledPSResource -ErrorAction SilentlyContinue | Where-Object Repository -eq 'PSGallery')
$modules = @($installed | Group-Object Name | ForEach-Object { $_.Group | Sort-Object Version -Descending | Select-Object -First 1 })
$online = @{}
if ($modules.Count -gt 0) {
    $modules.Name | ForEach-Object -ThrottleLimit 16 -Parallel {
        Find-PSResource -Name $_ -Repository PSGallery -ErrorAction SilentlyContinue
    } | ForEach-Object { $online[$_.Name] = $_ }
}
function Format-Version($r) { if ($r.Prerelease) { "$($r.Version)-$($r.Prerelease)" } else { [string]$r.Version } }
$items = foreach ($m in $modules) {
    $o = $online[$m.Name]
    [pscustomobject]@{
        Name     = $m.Name
        Version  = Format-Version $m
        Update   = if ($o -and $o.Version -gt $m.Version) { Format-Version $o } else { $null }
        Author   = $m.Author
        Location = $m.InstalledLocation
        AllUsers = $m.InstalledLocation -like "$env:ProgramFiles*"
    }
}
ConvertTo-Json -InputObject @($items) -Compress
"#;
    let salida = match procesos::powershell(SCRIPT, procesos::CONSULTA) {
        Ok(s) => s,
        Err(Fallo::NoEncontrado(_)) => return Ok(Vec::new()), // Sin PowerShell 7 no hay Get-InstalledPSResource.
        Err(e) => return Err(e.to_string()),
    };
    if !salida.exito() {
        return Err(salida.resumen_error());
    }
    leer(&salida.salida)
}

fn leer(json: &str) -> Result<Vec<Paquete>, String> {
    let modulos: Vec<Modulo> = serde_json::from_str(json.trim()).map_err(|e| {
        tf!(
            "respuesta inesperada de PowerShell: {e}",
            "unexpected response from PowerShell: {e}"
        )
    })?;
    Ok(modulos
        .into_iter()
        .map(|m| {
            let (seguridad, nota) = if m.update.is_none() {
                (Seguridad::Segura, None)
            } else if m.all_users {
                (
                    Seguridad::Bloqueada,
                    Some(tf!(
                        "Instalado para todos los usuarios: actualízalo desde una PowerShell como \
                         administrador (Update-PSResource {}).",
                        "Installed for all users: update it from PowerShell as administrator \
                         (Update-PSResource {}).",
                        m.name
                    )),
                )
            } else if version::es_mayor(Some(&m.version), m.update.as_deref()) {
                (
                    Seguridad::Mayor,
                    Some(t!(
                        "Cambio de versión mayor. La versión anterior se conserva, pero los \
                         scripts que no fijen versión usarán la nueva.",
                        "Major version change. The previous version is kept, but scripts that do \
                         not pin a version will use the new one."
                    )
                        .to_owned()),
                )
            } else {
                (Seguridad::Segura, None)
            };
            Paquete {
                id: Some(m.name.clone()),
                nombre: m.name,
                version: Some(m.version),
                disponible: m.update,
                seguridad,
                nota,
                editor: m.author,
                carpeta: m.location,
                fuente: Some(Fuente::PowerShell),
                dato: Some(
                    if m.all_users {
                        "AllUsers"
                    } else {
                        "CurrentUser"
                    }
                    .to_owned(),
                ),
                desinstalable: !m.all_users,
                actualizable: true,
                ..Default::default()
            }
        })
        .collect())
}

/// Todos los módulos en una sola orden: así un módulo y sus dependencias (Microsoft.Graph y sus submódulos) se
/// instalan juntos. Después se comprueba qué ha llegado de verdad a la versión nueva. Devuelve los fallos.
pub fn actualizar(paquetes: &[Paquete], progreso: &dyn Fn(&str)) -> Vec<String> {
    let objetivos: Vec<&Paquete> = paquetes
        .iter()
        .filter(|p| p.aplicable() && p.dato.as_deref() == Some("CurrentUser"))
        .collect();
    if objetivos.is_empty() {
        return Vec::new();
    }
    progreso(&tf!(
        "PowerShell: actualizando {} módulos en un solo paso…",
        "PowerShell: updating {} modules in one step…",
        objetivos.len()
    ));
    let tabla = objetivos
        .iter()
        .map(|p| {
            format!(
                "{} = {}",
                procesos::ps_comillas(p.id.as_deref().unwrap_or(&p.nombre)),
                procesos::ps_comillas(p.destino().unwrap_or_default())
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    let script = format!(
        r#"$targets = @{{ {tabla} }}
$errs = @()
Update-PSResource -Name @($targets.Keys) -Repository PSGallery -Scope CurrentUser -TrustRepository -AcceptLicense `
    -ErrorAction SilentlyContinue -ErrorVariable +errs
$failed = foreach ($name in $targets.Keys) {{
    $wanted = [version]($targets[$name] -replace '-.*$', '')
    $have = Get-InstalledPSResource -Name $name -ErrorAction SilentlyContinue |
        Sort-Object Version -Descending | Select-Object -First 1
    if (-not $have -or $have.Version -lt $wanted) {{
        $why = $errs | Where-Object {{ "$_" -match [regex]::Escape($name) }} | Select-Object -First 1
        "$name ($(if ($why) {{ "$why" }} else {{ '{}' }}))"
    }}
}}
ConvertTo-Json -InputObject @($failed) -Compress"#,
        t!(
            "no se instaló la versión nueva",
            "the new version was not installed"
        )
    );
    let resultado = procesos::powershell(&script, procesos::INSTALACION);
    let error = match resultado {
        Ok(s) if s.exito() => {
            return serde_json::from_str::<Vec<String>>(s.salida.trim()).unwrap_or_default();
        }
        Ok(s) => s.resumen_error(),
        Err(e) => e.to_string(),
    };

    // La orden ha terminado con error (a veces por un solo módulo, o por avisos), pero puede que la mayoría se haya
    // instalado: se comprueba qué versión ha quedado de cada uno antes de dar nada por fallado.
    let comprobar = format!(
        r#"$targets = @{{ {tabla} }}
$ok = foreach ($name in $targets.Keys) {{
    $wanted = [version]($targets[$name] -replace '-.*$', '')
    $have = Get-InstalledPSResource -Name $name -ErrorAction SilentlyContinue |
        Sort-Object Version -Descending | Select-Object -First 1
    if ($have -and $have.Version -ge $wanted) {{ $name }}
}}
ConvertTo-Json -InputObject @($ok) -Compress"#
    );
    let actualizados: Vec<String> = procesos::powershell(&comprobar, procesos::CONSULTA)
        .ok()
        .filter(procesos::Salida::exito)
        .and_then(|s| serde_json::from_str(s.salida.trim()).ok())
        .unwrap_or_default();
    objetivos
        .iter()
        .filter(|p| {
            !actualizados
                .iter()
                .any(|a| util::igual(a, p.id.as_deref().unwrap_or(&p.nombre)))
        })
        .map(|p| format!("{} ({error})", p.nombre))
        .collect()
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn lee_los_modulos() {
        let p = leer(r#"[{"Name":"Az","Version":"1.0","Update":"2.0","Author":"MS","Location":"C:\\x","AllUsers":false},
                        {"Name":"Pester","Version":"3.4","Update":"5.0","Author":null,"Location":"C:\\Program Files","AllUsers":true}]"#)
            .unwrap();
        assert_eq!(p[0].seguridad, Seguridad::Mayor);
        assert_eq!(p[1].seguridad, Seguridad::Bloqueada);
        assert_eq!(p[1].dato.as_deref(), Some("AllUsers"));
        assert!(!p[1].aplicable());
    }
}
