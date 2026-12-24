use aws_lc_rs::constant_time::verify_slices_are_equal;
use aws_lc_rs::digest::{SHA256, digest};
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::secrets::{SecretProtector, SecretPurpose};
use eggmail_storage::records::RelayRoute;
use eggmail_storage::stores::config::ConfigStore;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::LOG_SOURCE;
use crate::error::{Result, ServerError};
use crate::settings::delivery::{RelaySettings, RelayTlsMode};
use crate::settings::simple_variables::normalize_host_name;

pub const ROUTE_NAME: &str = "configuration-relay";
pub const DEFAULT_PRIORITY: i64 = 100;
const IMPLICIT_TLS_PORT: u16 = 465;

pub fn route_id() -> Uuid {
    let digest = digest(&SHA256, format!("eggmail:{ROUTE_NAME}").as_bytes());
    let (start, _) = digest.as_ref().split_first_chunk().expect("a SHA-256 digest is longer than an id");
    Uuid::from_bytes(*start)
}

pub async fn apply(
    relay: &RelaySettings,
    config: &ConfigStore,
    secrets: &dyn SecretProtector,
    log: &dyn MtaLog,
) -> Result<()> {
    let id = route_id();
    let routes = config.relay_routes().await?;
    let existing = routes.iter().find(|route| route.id == id);
    let Some(address) = &relay.address else {
        if existing.is_some() {
            config.delete_relay_route(id).await?;
            let message = format!(
                "The relay route '{ROUTE_NAME}' was removed: EGGMAIL_RELAY (Delivery:Relay:Address) is no longer set."
            );
            log.write(LogLevel::Information, LOG_SOURCE, &message, None);
        }

        return Ok(());
    };
    if routes.iter().any(|route| route.id != id && route.name.eq_ignore_ascii_case(ROUTE_NAME)) {
        return Err(ServerError::new(format!(
            "A relay route named '{ROUTE_NAME}' exists that this server did not create from EGGMAIL_RELAY. Rename it \
             in the dashboard (Relay routes) or remove EGGMAIL_RELAY."
        )));
    }

    let (host, port) = host_and_port(address)?;
    let default_mode = if port == IMPLICIT_TLS_PORT { RelayTlsMode::Implicit } else { RelayTlsMode::Verify };
    let wanted = RelayRoute {
        id,
        name: ROUTE_NAME.to_owned(),
        host,
        port,
        tls_mode: relay.tls_mode.unwrap_or(default_mode).name().to_owned(),
        user_name: relay.user.as_ref().map(|user| user.trim().to_owned()),
        password_protected: protected_password(relay, existing, secrets)?,
        priority: existing.map_or(DEFAULT_PRIORITY, |route| route.priority),
        enabled: existing.is_none_or(|route| route.enabled),
        domains: existing.map_or_else(|| vec!["*".to_owned()], |route| route.domains.clone()),
        sending_domains: existing.map_or_else(Vec::new, |route| route.sending_domains.clone()),
    };
    if existing == Some(&wanted) {
        return Ok(());
    }

    config.upsert_relay_route(&wanted).await?;
    let action = if existing.is_some() { "updated" } else { "created" };
    let login = wanted.user_name.as_ref().map_or("no login".to_owned(), |user| format!("login {user}"));
    let message = format!(
        "Relay route '{ROUTE_NAME}' {action} from the configuration: {}:{port}, TLS mode {}, {login}. Direct delivery \
         is still tried first.",
        wanted.host, wanted.tls_mode
    );
    log.write(LogLevel::Information, LOG_SOURCE, &message, None);
    Ok(())
}

fn host_and_port(address: &str) -> Result<(String, u16)> {
    let parts = address.trim().rsplit_once(':');
    let usable = parts.and_then(|(host, port)| Some((normalize_host_name(host)?, port.parse().ok()?)));
    usable.ok_or_else(|| ServerError::new("Delivery:Relay:Address (EGGMAIL_RELAY) is not host:port."))
}

fn protected_password(
    relay: &RelaySettings,
    existing: Option<&RelayRoute>,
    secrets: &dyn SecretProtector,
) -> Result<Option<Vec<u8>>> {
    if relay.user.is_none() {
        return Ok(None);
    }

    let password = password_of(relay)?;
    let stored = existing.and_then(|route| route.password_protected.as_ref());
    let still_opens = |stored: &&Vec<u8>| {
        let opened = secrets.unprotect(stored, SecretPurpose::RelayPassword).map(Zeroizing::new);
        opened.is_ok_and(|opened| verify_slices_are_equal(&opened, password.as_bytes()).is_ok())
    };
    match stored.filter(still_opens) {
        Some(stored) => Ok(Some(stored.clone())),
        None => Ok(Some(secrets.protect(password.as_bytes(), SecretPurpose::RelayPassword)?)),
    }
}

fn password_of(relay: &RelaySettings) -> Result<Zeroizing<String>> {
    if let Some(password) = &relay.password {
        return Ok(Zeroizing::new(password.clone()));
    }

    let file = relay.password_file.as_ref().ok_or_else(|| {
        ServerError::new("Delivery:Relay:User needs Delivery:Relay:Password or Delivery:Relay:PasswordFile.")
    })?;
    let shown = file.display();
    let content = std::fs::read_to_string(file).map(Zeroizing::new).map_err(|error| {
        ServerError::new(format!(
            "The relay password file '{shown}' cannot be read ({error}). Create it, or fix EGGMAIL_RELAY_PASSWORD_FILE."
        ))
    })?;
    let password = content.trim();
    if password.is_empty() {
        return Err(ServerError::new(format!("The relay password file '{shown}' is empty.")));
    }

    Ok(Zeroizing::new(password.to_owned()))
}
