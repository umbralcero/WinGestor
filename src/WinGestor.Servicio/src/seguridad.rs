//! Permisos de Windows: descriptores de seguridad (SDDL) para la tubería y para las carpetas del servicio.

use std::io;
use std::path::Path;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
    SetNamedSecurityInfoW,
};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, IsWellKnownSid, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, WinLocalSystemSid,
};
use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;

use crate::sistema::ancho;

/// Descriptor de seguridad creado a partir de SDDL (se libera al soltarlo).
pub struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    pub fn desde_sddl(sddl: &str) -> io::Result<Self> {
        let texto = ancho(sddl);
        let mut descriptor = null_mut();
        // SAFETY: cadena terminada en cero; Windows reserva el descriptor (se libera en Drop).
        let bien = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                texto.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        };
        if bien == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(descriptor))
    }

    /// SECURITY_ATTRIBUTES que apuntan a este descriptor (válidos mientras viva `self`).
    pub fn atributos(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }

    fn dacl(&self) -> io::Result<*mut ACL> {
        let (mut presente, mut dacl, mut por_defecto) = (0, null_mut(), 0);
        // SAFETY: el descriptor es válido mientras viva `self`.
        if unsafe { GetSecurityDescriptorDacl(self.0, &mut presente, &mut dacl, &mut por_defecto) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(dacl)
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: lo reservó ConvertStringSecurityDescriptorToSecurityDescriptorW.
        unsafe { LocalFree(self.0) };
    }
}

/// Solo SYSTEM y los administradores pueden modificar; los usuarios, leer. Sin herencia de la carpeta de arriba.
const PERMISOS_CARPETA: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";

/// Crea una carpeta que solo pueden modificar SYSTEM y los administradores.
///
/// - `debe_ser_nueva`: si ya existe, falla (alguien la ha creado antes: no se usa).
/// - `propietario_system`: la carpeta queda a nombre de SYSTEM (solo cuando se ejecuta como SYSTEM), para que
///   la limpieza pueda reconocer después las que creó el servicio.
pub fn crear_carpeta_protegida(ruta: &Path, debe_ser_nueva: bool, propietario_system: bool) -> io::Result<()> {
    let sddl = if propietario_system { format!("O:SY{PERMISOS_CARPETA}") } else { PERMISOS_CARPETA.to_owned() };
    let descriptor = Descriptor::desde_sddl(&sddl)?;
    let atributos = descriptor.atributos();
    let texto = ancho(ruta);
    // SAFETY: ruta terminada en cero; los atributos viven hasta el final de la función.
    if unsafe { CreateDirectoryW(texto.as_ptr(), &atributos) } != 0 {
        return Ok(());
    }

    let error = io::Error::last_os_error();
    if debe_ser_nueva || error.raw_os_error() != Some(ERROR_ALREADY_EXISTS as i32) {
        return Err(error);
    }

    // Ya existía (p. ej. la del registro): se le ponen los mismos permisos.
    let dacl = descriptor.dacl()?;
    // SAFETY: ruta terminada en cero; la DACL pertenece al descriptor, que sigue vivo.
    let codigo = unsafe {
        SetNamedSecurityInfoW(
            texto.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            dacl,
            null_mut(),
        )
    };
    if codigo != 0 {
        return Err(io::Error::from_raw_os_error(codigo as i32));
    }
    Ok(())
}

/// True si el propietario del archivo o la carpeta es SYSTEM.
pub fn es_de_system(ruta: &Path) -> bool {
    let texto = ancho(ruta);
    let (mut propietario, mut descriptor) = (null_mut(), null_mut());
    // SAFETY: ruta terminada en cero; el descriptor lo reserva Windows y se libera aquí.
    unsafe {
        if GetNamedSecurityInfoW(
            texto.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut propietario,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        ) != 0
        {
            return false;
        }
        let es_system = !propietario.is_null() && IsWellKnownSid(propietario, WinLocalSystemSid) != 0;
        LocalFree(descriptor);
        es_system
    }
}
