use std::sync::Arc;

use eggmail_core::log::{LogLevel, MtaLog};
use rustls::RootCertStore;

const LOG_SOURCE: &str = "startup";

pub fn load(log: &dyn MtaLog) -> Arc<RootCertStore> {
    let found = rustls_native_certs::load_native_certs();
    let mut roots = RootCertStore::empty();
    let (added, _) = roots.add_parsable_certificates(found.certs);
    if added == 0 {
        let reasons: Vec<_> = found.errors.iter().map(ToString::to_string).collect();
        let message = format!(
            "This system has no trusted root certificates, so every certificate of another server is refused: install \
             its ca-certificates package, or name a file with SSL_CERT_FILE. {}",
            reasons.join("; ")
        );
        log.write(LogLevel::Warning, LOG_SOURCE, message.trim_end(), None);
    }

    Arc::new(roots)
}
