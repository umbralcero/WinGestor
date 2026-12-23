//! Apps de Microsoft Store y paquetes MSIX/AppX del usuario actual (API de Windows, sin permisos de administrador).

use windows::ApplicationModel::{Package, PackageSignatureKind};
use windows::Management::Deployment::PackageManager;
use windows::core::HSTRING;

use crate::modelo::{Fuente, Paquete};

pub fn cargar() -> Result<Vec<Paquete>, String> {
    let gestor = PackageManager::new().map_err(|e| {
        tf!(
            "no se pudo abrir el gestor de paquetes: {e}",
            "could not open the package manager: {e}"
        )
    })?;
    // Cadena vacía = usuario actual.
    let lista = gestor
        .FindPackagesByUserSecurityId(&HSTRING::new())
        .map_err(|e| {
            tf!(
                "no se pudo leer la lista de apps: {e}",
                "could not read the list of apps: {e}"
            )
        })?;
    let mut paquetes = Vec::new();
    for paquete in lista {
        if let Some(p) = leer(&paquete) {
            paquetes.push(p);
        }
    }
    Ok(paquetes)
}

/// Desinstala una app por su PackageFullName.
pub fn desinstalar(nombre_completo: &str) -> Result<(), String> {
    let gestor = PackageManager::new().map_err(|e| {
        tf!(
            "no se pudo abrir el gestor de paquetes: {e}",
            "could not open the package manager: {e}"
        )
    })?;
    let resultado = gestor
        .RemovePackageAsync(&HSTRING::from(nombre_completo))
        .and_then(|operacion| operacion.join())
        .map_err(|e| e.message().to_string())?;
    match resultado.ExtendedErrorCode() {
        Ok(codigo) if codigo.is_err() => Err(resultado
            .ErrorText()
            .map(|t| t.to_string_lossy())
            .unwrap_or_else(|_| codigo.message())),
        _ => Ok(()),
    }
}

fn leer(paquete: &Package) -> Option<Paquete> {
    // Fuera frameworks, paquetes de idioma y componentes del sistema.
    if paquete.IsFramework().unwrap_or(true)
        || paquete.IsResourcePackage().unwrap_or(true)
        || paquete.SignatureKind().ok() == Some(PackageSignatureKind::System)
    {
        return None;
    }
    let id = paquete.Id().ok()?;
    let v = id.Version().ok()?;
    // Algunos paquetes fallan al leer el nombre si su manifiesto está dañado.
    let texto = |valor: windows::core::Result<HSTRING>| {
        valor
            .ok()
            .map(|t| t.to_string_lossy())
            .filter(|t| !t.trim().is_empty())
    };
    Some(Paquete {
        nombre: texto(paquete.DisplayName()).or_else(|| texto(id.Name()))?,
        version: Some(format!(
            "{}.{}.{}.{}",
            v.Major, v.Minor, v.Build, v.Revision
        )),
        editor: texto(paquete.PublisherDisplayName()),
        carpeta: texto(paquete.InstalledPath()),
        fuente: Some(Fuente::Store),
        dato: texto(id.FullName()),
        desinstalable: true,
        equipo: Some(false),
        ..Default::default()
    })
}

#[cfg(test)]
mod pruebas {
    #[test]
    fn carga_apps() {
        let apps = super::cargar().unwrap();
        assert!(apps.iter().all(|a| a.dato.is_some()));
    }
}
