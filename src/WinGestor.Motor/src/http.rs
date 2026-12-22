//! Cliente HTTP (TLS de Windows) para OSV.dev, los índices de PyTorch, GitHub y los proveedores de IA.

use std::sync::OnceLock;
use std::time::Duration;

use ureq::Agent;

use crate::util::VERSION;

/// Cliente compartido: identifica a WinGestor (sin nada del equipo ni del usuario) y tiene límite de tiempo.
pub fn cliente() -> &'static Agent {
    static CLIENTE: OnceLock<Agent> = OnceLock::new();
    CLIENTE.get_or_init(|| {
        Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(60)))
            .user_agent(format!("WinGestor/{VERSION}"))
            .http_status_as_error(true)
            // TLS de Windows con sus certificados raíz (los mismos que usan el sistema), no la
            // lista que trae ureq.
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::NativeTls)
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .build()
            .new_agent()
    })
}

/// Texto de una página.
pub fn texto(url: &str) -> Result<String, String> {
    cliente()
        .get(url)
        .call()
        .map_err(|e| format!("{url}: {e}"))?
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("{url}: {e}"))
}

#[cfg(test)]
mod pruebas {
    /// HTTPS con los certificados de Windows. Necesita red: `cargo test -- --ignored https`.
    #[test]
    #[ignore]
    fn https_con_los_certificados_de_windows() {
        let texto = super::texto("https://pypi.org/pypi/six/json").unwrap();
        assert!(texto.contains("\"name\":\"six\"") || texto.contains("\"name\": \"six\""));
        assert!(
            super::texto("https://self-signed.badssl.com/").is_err(),
            "debe rechazar certificados no válidos"
        );
    }
}
