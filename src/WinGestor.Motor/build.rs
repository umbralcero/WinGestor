//! Icono, manifiesto y versión de Windows del .exe. La versión es la de WinGestor (archivo VERSION): el motor
//! va siempre en el mismo MSI que WinGestor.exe y el icono.

const VERSION: &str = "../../VERSION";
const ICONO: &str = "../recursos/app.ico";

fn main() {
    println!("cargo:rerun-if-changed={VERSION}");
    println!("cargo:rerun-if-changed={ICONO}");
    println!("cargo:rerun-if-env-changed=WINGESTOR_SERVICIO_SHA256");

    let version = std::fs::read_to_string(VERSION)
        .expect("no se puede leer VERSION")
        .trim()
        .to_owned();
    println!("cargo:rustc-env=WINGESTOR_VERSION={version}");

    let partes: Vec<u64> = version
        .split('.')
        .map(|p| p.parse().expect("versión no válida"))
        .collect();
    let empaquetada = partes
        .iter()
        .chain(std::iter::repeat(&0))
        .take(4)
        .fold(0u64, |v, p| (v << 16) | p);

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut recurso = winresource::WindowsResource::new();
        recurso
            .set_icon(ICONO) // Identificador 1: el de los diálogos.
            .set_manifest(MANIFIESTO)
            .set_version_info(winresource::VersionInfo::FILEVERSION, empaquetada)
            .set_version_info(winresource::VersionInfo::PRODUCTVERSION, empaquetada)
            .set("FileVersion", &version)
            .set("ProductVersion", &version)
            .set("ProductName", "WinGestor")
            .set("FileDescription", "WinGestor: motor de actualizaciones")
            .set("CompanyName", "umbralcero")
            .set("LegalCopyright", "Copyright (c) 2026 umbralcero")
            .set("InternalName", "WinGestor.Motor")
            .set("OriginalFilename", "WinGestor.Motor.exe");
        recurso
            .compile()
            .expect("no se pudo compilar el recurso de Windows (icono, manifiesto y versión)");
    }
}

/// Sin permisos de administrador; nítido en pantallas con escala; controles con el aspecto actual de Windows
/// (Common Controls 6) en la ventanita que pregunta por los programas abiertos.
const MANIFIESTO: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false" />
      </requestedPrivileges>
    </security>
  </trustInfo>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
        processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*" />
    </dependentAssembly>
  </dependency>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}" />
    </application>
  </compatibility>
</assembly>
"#;
