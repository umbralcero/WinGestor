//! Las fuentes de paquetes. Cada una sabe listar lo instalado (y, en la fase de aplicar, actualizarlo).

pub mod npm;
pub mod pip;
pub mod planes;
pub mod powershell;
pub mod python;
pub mod pytorch;
pub mod registro;
pub mod store;
pub mod winget;
