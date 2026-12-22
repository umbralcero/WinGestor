//! Icono y versión de Windows del .exe. La versión es la de WinGestor (archivo VERSION), como en los demás programas.

const VERSION: &str = "../../VERSION";

fn main() {
    println!("cargo:rerun-if-changed={VERSION}");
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

    // La autoactualización usa option_env!("WINGESTOR_GITHUB_REPOSITORY"): recompilar si cambia.
    println!("cargo:rerun-if-env-changed=WINGESTOR_GITHUB_REPOSITORY");
    println!("cargo:rerun-if-changed=../recursos/app.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut recurso = winresource::WindowsResource::new();
        recurso
            .set_icon("../recursos/app.ico")
            .set_version_info(winresource::VersionInfo::FILEVERSION, empaquetada)
            .set_version_info(winresource::VersionInfo::PRODUCTVERSION, empaquetada)
            .set("FileVersion", &version)
            .set("ProductVersion", &version)
            .set("ProductName", "WinGestor")
            .set("FileDescription", "WinGestor: servicio de actualizaciones de todo el equipo")
            .set("CompanyName", "umbralcero")
            .set("LegalCopyright", "Copyright (c) 2026 umbralcero")
            .set("InternalName", "WinGestor.Servicio")
            .set("OriginalFilename", "WinGestor.Servicio.exe");
        recurso
            .compile()
            .expect("no se pudo compilar el recurso de Windows (icono y versión)");
    }
}
