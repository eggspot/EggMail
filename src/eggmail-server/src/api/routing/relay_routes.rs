use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use eggmail_core::ids;
use eggmail_core::log::LogLevel;
use eggmail_core::secrets::SecretPurpose;
use eggmail_dns::mx::{MxResolver, MxResolverOptions, is_special_address};
use eggmail_policy::route_planner::DIRECT_ROUTE_NAME;
use eggmail_storage::records::RelayRoute;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::Routing;
use super::patterns::{EVERY_DOMAIN, do_overlap, normalize_host, normalize_pattern, suffix_of};
use super::tls_policies::is_strict;
use crate::api::answers::{self, Answer};
use crate::api::authentication::Caller;
use crate::api::call::Call;
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::text::{has_unsafe_character, is_longer_than};
use crate::api::{Api, BASE_PATH, LOG_SOURCE};
use crate::domains::names::is_address;
use crate::settings::delivery::RelayTlsMode;
use crate::settings::values::SettingValue;

const MAX_ROUTES: usize = 50;
const MAX_DOMAINS: usize = 100;
const MAX_NAME_LENGTH: usize = 64;
const MAX_USER_NAME_CHARS: usize = 255;
const MAX_PASSWORD_CHARS: usize = 512;
const MAX_PRIORITY: i64 = 1000;
const DEFAULT_PRIORITY: i64 = 100;
const SUBMISSION_PORT: u16 = 587;
const IMPLICIT_TLS_PORT: u16 = 465;
const MAX_POLICIES_NAMED: usize = 3;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewRouteRequest {
    name: Option<String>,
    host: Option<String>,
    port: Option<i64>,
    tls_mode: Option<String>,
    user_name: Option<String>,
    password: Option<String>,
    priority: Option<i64>,
    enabled: Option<bool>,
    domains: Option<Vec<String>>,
    sending_domains: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RouteChangeRequest {
    name: Option<String>,
    host: Option<String>,
    port: Option<i64>,
    tls_mode: Option<String>,
    user_name: Option<String>,
    password: Option<String>,
    remove_credentials: Option<bool>,
    priority: Option<i64>,
    enabled: Option<bool>,
    domains: Option<Vec<String>>,
    sending_domains: Option<Vec<String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RouteAnswer {
    id: String,
    name: String,
    host: String,
    port: u16,
    tls_mode: String,
    user_name: Option<String>,
    has_password: bool,
    priority: i64,
    enabled: bool,
    domains: Vec<String>,
    sending_domains: Vec<String>,
    warnings: Vec<String>,
}

pub(crate) fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/relay-routes", get(list).post(create))
        .route("/relay-routes/{id}", get(show).patch(change).delete(remove))
}

async fn list(call: Call) -> Answer {
    call.admin().await?;
    let routing = Routing::load(&call.api).await?;
    answers::ok(&routing.routes.iter().map(|route| RouteAnswer::of(route, &routing)).collect::<Vec<_>>())
}

async fn show(call: Call) -> Answer {
    call.admin().await?;
    let routing = Routing::load(&call.api).await?;
    answers::ok(&RouteAnswer::of(&find(&call, &routing)?, &routing))
}

async fn create(call: Call) -> Answer {
    let admin = call.admin().await?;
    let request = call.read::<NewRouteRequest>().await?;
    let routes = Routing::load(&call.api).await?.routes;
    let id = ids::new_id_at(call.api.clock.now());
    let mut errors = FieldErrors::default();
    if routes.len() >= MAX_ROUTES {
        errors.add("name", format!("At most {MAX_ROUTES} relay routes."));
    }

    let tls_mode = request.tls_mode.as_deref().map_or(RelayTlsMode::Verify, |mode| usable_tls_mode(mode, &mut errors));
    let default_port = if tls_mode == RelayTlsMode::Implicit { IMPLICIT_TLS_PORT } else { SUBMISSION_PORT };
    let user_name = request.user_name.as_deref().map(str::trim).filter(|name| !name.is_empty());
    let password = request.password.as_deref().filter(|password| !password.is_empty());
    let mut route = RelayRoute {
        id,
        name: usable_name(request.name.as_deref().unwrap_or_default(), &routes, id, &mut errors),
        host: usable_host(request.host.as_deref().unwrap_or_default(), &mut errors),
        port: request.port.map_or(default_port, |port| usable_port(port, &mut errors)),
        tls_mode: tls_mode.name().to_owned(),
        user_name: user_name.map(str::to_owned),
        password_protected: None,
        priority: usable_priority(request.priority.unwrap_or(DEFAULT_PRIORITY), &mut errors),
        enabled: request.enabled.unwrap_or(true),
        domains: usable_domains(&request.domains.unwrap_or_default(), &mut errors),
        sending_domains: usable_sending_domains(&request.sending_domains.unwrap_or_default(), &mut errors),
    };
    check_login(Login { user_name, password, keeps_password: false }, tls_mode, &mut errors);
    errors.check()?;
    route.password_protected = password.map(|password| protect(&call.api, password)).transpose()?;
    call.api.storage.config.upsert_relay_route(&route).await?;
    note_change(&call.api, &admin, "created", &route);
    let mut answer = RouteAnswer::of(&route, &Routing::load(&call.api).await?);
    answer.warnings.extend(address_warning(&call.api, &route.host).await);
    answers::created(&format!("{BASE_PATH}/admin/relay-routes/{}", answer.id), &answer)
}

async fn change(call: Call) -> Answer {
    let admin = call.admin().await?;
    let routing = Routing::load(&call.api).await?;
    let current = find(&call, &routing)?;
    let request = call.read::<RouteChangeRequest>().await?;
    let mut errors = FieldErrors::default();
    let current_mode = RelayTlsMode::parse(&current.tls_mode).unwrap_or(RelayTlsMode::Verify);
    let tls_mode = request.tls_mode.as_deref().map_or(current_mode, |mode| usable_tls_mode(mode, &mut errors));
    let mut route = RelayRoute { tls_mode: tls_mode.name().to_owned(), ..current.clone() };
    if let Some(name) = &request.name {
        route.name = usable_name(name, &routing.routes, current.id, &mut errors);
    }

    if let Some(host) = &request.host {
        route.host = usable_host(host, &mut errors);
    }

    if let Some(port) = request.port {
        route.port = usable_port(port, &mut errors);
    }

    if let Some(priority) = request.priority {
        route.priority = usable_priority(priority, &mut errors);
    }

    if let Some(domains) = &request.domains {
        route.domains = usable_domains(domains, &mut errors);
    }

    if let Some(sending_domains) = &request.sending_domains {
        route.sending_domains = usable_sending_domains(sending_domains, &mut errors);
    }

    route.enabled = request.enabled.unwrap_or(current.enabled);
    change_login(&call.api, &mut route, &request, tls_mode, &mut errors)?;
    let is_moved = route.host != current.host || route.port != current.port || tls_mode != current_mode;
    let new_password = request.password.as_deref().filter(|password| !password.is_empty());
    if errors.is_empty() && is_moved && route.password_protected.is_some() && new_password.is_none() {
        let problem = "Changing the host, port or TLS mode of a route with a stored login needs the password again (or \
                       removeCredentials), so a stored secret is never sent somewhere you did not choose for it.";
        errors.add("password", problem);
    }

    errors.check()?;
    call.api.storage.config.upsert_relay_route(&route).await?;
    note_change(&call.api, &admin, "updated", &route);
    let mut answer = RouteAnswer::of(&route, &Routing::load(&call.api).await?);
    if route.host != current.host {
        answer.warnings.extend(address_warning(&call.api, &route.host).await);
    }

    answers::ok(&answer)
}

async fn remove(call: Call) -> Answer {
    let admin = call.admin().await?;
    let route = find(&call, &Routing::load(&call.api).await?)?;
    call.api.storage.config.delete_relay_route(route.id).await?;
    note_change(&call.api, &admin, "deleted", &route);
    answers::no_content()
}

fn find(call: &Call, routing: &Routing) -> Result<RelayRoute, ApiError> {
    let id = call.path_id("id");
    let route = routing.routes.iter().find(|route| Some(route.id) == id);
    route.cloned().ok_or_else(|| ApiError::not_found("Relay route not found."))
}

fn change_login(
    api: &Api,
    route: &mut RelayRoute,
    request: &RouteChangeRequest,
    tls_mode: RelayTlsMode,
    errors: &mut FieldErrors,
) -> Result<(), ApiError> {
    let user_name = request.user_name.as_deref().map(str::trim);
    if user_name == Some("") {
        errors.add("userName", "Cannot be empty; use removeCredentials to remove the credentials.");
        return Ok(());
    }

    if request.remove_credentials == Some(true) {
        if user_name.is_some() || request.password.is_some() {
            errors.add("removeCredentials", "Cannot be combined with userName or password.");
        }

        route.user_name = None;
        route.password_protected = None;
        return Ok(());
    }

    if user_name.is_none() && request.password.is_none() {
        if route.user_name.is_some() && tls_mode == RelayTlsMode::None {
            let problem = "Not with stored credentials: the password would be sent in plaintext. Remove the \
                           credentials first.";
            errors.add("tlsMode", problem);
        }

        return Ok(());
    }

    let is_same_user = user_name.is_none_or(|name| route.user_name.as_deref() == Some(name));
    let user_name = user_name.map(str::to_owned).or_else(|| route.user_name.clone());
    let password = request.password.as_deref().filter(|password| !password.is_empty());
    let keeps_password = is_same_user && route.password_protected.is_some();
    check_login(Login { user_name: user_name.as_deref(), password, keeps_password }, tls_mode, errors);
    if errors.is_empty() {
        route.user_name = user_name;
        if let Some(password) = password {
            route.password_protected = Some(protect(api, password)?);
        }
    }

    Ok(())
}

struct Login<'a> {
    user_name: Option<&'a str>,
    password: Option<&'a str>,
    keeps_password: bool,
}

fn check_login(login: Login<'_>, tls_mode: RelayTlsMode, errors: &mut FieldErrors) {
    let Some(user_name) = login.user_name else {
        if login.password.is_some() {
            errors.add("userName", "A password needs a user name.");
        }

        return;
    };
    if is_longer_than(user_name, MAX_USER_NAME_CHARS) || has_unsafe_character(user_name) {
        errors.add("userName", format!("Use at most {MAX_USER_NAME_CHARS} characters without control characters."));
    }

    match login.password {
        None if !login.keeps_password => errors.add("password", "A password is required with a user name."),
        Some(password) if is_longer_than(password, MAX_PASSWORD_CHARS) || password.contains(['\r', '\n', '\0']) => {
            errors.add("password", format!("Use at most {MAX_PASSWORD_CHARS} characters, without line breaks."));
        }
        _ => {}
    }

    if tls_mode == RelayTlsMode::None {
        let problem = "Credentials need TLS: with tlsMode none the password would be sent in plaintext.";
        errors.add("tlsMode", problem);
    }
}

fn protect(api: &Api, password: &str) -> Result<Vec<u8>, ApiError> {
    Ok(api.secrets.protect(password.as_bytes(), SecretPurpose::RelayPassword)?)
}

fn usable_tls_mode(text: &str, errors: &mut FieldErrors) -> RelayTlsMode {
    RelayTlsMode::parse(text).unwrap_or_else(|| {
        errors.add("tlsMode", format!("Must be {}.", RelayTlsMode::expected()));
        RelayTlsMode::Verify
    })
}

fn usable_name(text: &str, routes: &[RelayRoute], id: Uuid, errors: &mut FieldErrors) -> String {
    let name = text.trim();
    let is_allowed = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-');
    let is_well_formed = (1..=MAX_NAME_LENGTH).contains(&name.len())
        && name.starts_with(|first: char| first.is_ascii_alphanumeric())
        && name.bytes().all(is_allowed);
    if !is_well_formed {
        let problem = "Use 1 to 64 letters, digits, dot, dash or underscore, starting with a letter or digit.";
        errors.add("name", problem);
    } else if name.eq_ignore_ascii_case(DIRECT_ROUTE_NAME) {
        errors.add("name", format!("\"{DIRECT_ROUTE_NAME}\" is the name of direct delivery."));
    } else if routes.iter().any(|route| route.id != id && route.name.eq_ignore_ascii_case(name)) {
        errors.add("name", "A relay route with this name already exists.");
    }

    name.to_owned()
}

fn usable_host(text: &str, errors: &mut FieldErrors) -> String {
    let host = text.trim();
    let bare = host.trim_matches(['[', ']']).trim_end_matches('.');
    let last_label = bare.rsplit('.').next().unwrap_or_default();
    let ends_in_number = !last_label.is_empty() && last_label.bytes().all(|byte| byte.is_ascii_digit());
    if is_address(bare) || bare.contains(':') || ends_in_number {
        let problem = "Use a host name such as smtp.relay.example, not an IP address: the address is looked up in DNS.";
        errors.add("host", problem);
        return String::new();
    }

    normalize_host(host).unwrap_or_else(|| {
        errors.add("host", "Enter a host name such as smtp.relay.example.");
        String::new()
    })
}

fn usable_port(port: i64, errors: &mut FieldErrors) -> u16 {
    u16::try_from(port).ok().filter(|port| *port > 0).unwrap_or_else(|| {
        errors.add("port", "Must be between 1 and 65535.");
        SUBMISSION_PORT
    })
}

fn usable_priority(priority: i64, errors: &mut FieldErrors) -> i64 {
    if !(0..=MAX_PRIORITY).contains(&priority) {
        errors.add("priority", format!("Must be between 0 and {MAX_PRIORITY} (lower numbers are tried first)."));
    }

    priority
}

fn usable_domains(domains: &[String], errors: &mut FieldErrors) -> Vec<String> {
    let mut patterns = Vec::with_capacity(domains.len().min(MAX_DOMAINS));
    if domains.is_empty() {
        let problem = "Name at least one recipient domain: a relay is only used for the domains it lists. Use \"*\" \
                       for all of them.";
        errors.add("domains", problem);
        return patterns;
    }

    if domains.len() > MAX_DOMAINS {
        errors.add("domains", format!("At most {MAX_DOMAINS} domains per route."));
        return patterns;
    }

    for (index, domain) in domains.iter().enumerate() {
        match normalize_pattern(domain) {
            Some(pattern) if patterns.contains(&pattern) => {}
            Some(pattern) => patterns.push(pattern),
            None => {
                let problem = "Use a domain name, \"*.suffix\" for every subdomain at any depth (not the domain \
                               itself), or \"*\" for every domain.";
                errors.add(format!("domains[{index}]"), problem);
            }
        }
    }

    patterns
}

fn usable_sending_domains(domains: &[String], errors: &mut FieldErrors) -> Vec<String> {
    let mut names = Vec::with_capacity(domains.len().min(MAX_DOMAINS));
    if domains.len() > MAX_DOMAINS {
        errors.add("sendingDomains", format!("At most {MAX_DOMAINS} domains per route."));
        return names;
    }

    for (index, domain) in domains.iter().enumerate() {
        match normalize_pattern(domain).filter(|name| !name.contains('*')) {
            Some(name) if names.contains(&name) => {}
            Some(name) => names.push(name),
            None => errors.add(format!("sendingDomains[{index}]"), "Use the name of a domain that sends mail."),
        }
    }

    names
}

async fn address_warning(api: &Api, host: &str) -> Option<String> {
    if api.settings().delivery.allows_private_mx_addresses {
        return None;
    }

    let options = MxResolverOptions { exclude_special_addresses: false, ..MxResolverOptions::default() };
    let resolver = MxResolver::new(Arc::clone(&api.dns), options).ok()?;
    let is_unusable = resolver.resolve_host(host).await.addresses.into_iter().any(is_special_address);
    is_unusable.then(|| {
        format!(
            "{host} resolves to a loopback or reserved address, which is not used unless \
             Delivery:AllowPrivateMxAddresses is true: this route will not carry mail."
        )
    })
}

fn note_change(api: &Api, actor: &Caller, action: &str, route: &RelayRoute) {
    let message = format!(
        "Relay route {} ({}) {action} by {}: host {}:{}, tlsMode {}, user {}, password {}, priority {}, enabled {}, \
         domains {}{}",
        route.name,
        ids::compact(route.id),
        actor.name,
        route.host,
        route.port,
        route.tls_mode,
        route.user_name.as_deref().unwrap_or("(none)"),
        if route.password_protected.is_some() { "set" } else { "none" },
        route.priority,
        route.enabled,
        route.domains.join(","),
        if route.sending_domains.is_empty() {
            String::new()
        } else {
            format!(", only for mail of {}", route.sending_domains.join(","))
        }
    );
    api.log.write(LogLevel::Information, LOG_SOURCE, &message, None);
    (api.refresh_routes)();
}

impl RouteAnswer {
    fn of(route: &RelayRoute, routing: &Routing) -> Self {
        Self {
            id: ids::compact(route.id),
            name: route.name.clone(),
            host: route.host.clone(),
            port: route.port,
            tls_mode: route.tls_mode.to_ascii_lowercase(),
            user_name: route.user_name.clone(),
            has_password: route.password_protected.is_some(),
            priority: route.priority,
            enabled: route.enabled,
            domains: route.domains.clone(),
            sending_domains: route.sending_domains.clone(),
            warnings: warnings_about(route, routing),
        }
    }
}

fn warnings_about(route: &RelayRoute, routing: &Routing) -> Vec<String> {
    let mut warnings = Vec::new();
    let tls_mode = RelayTlsMode::parse(&route.tls_mode);
    let skips_validation = matches!(tls_mode, Some(RelayTlsMode::Required | RelayTlsMode::StartTls));
    if route.user_name.is_some() && skips_validation {
        warnings.push(
            "The certificate of this relay is not validated, so the password could be given to an impostor. Use \
             tlsMode verify or implicit."
                .to_owned(),
        );
    }

    match tls_mode {
        Some(RelayTlsMode::StartTls) => {
            warnings.push("TLS is only used when the relay offers it, and its certificate is not validated.".to_owned())
        }
        Some(RelayTlsMode::None) => warnings.push("Mail goes to this relay in plaintext.".to_owned()),
        _ => {}
    }

    if !route.sending_domains.is_empty() {
        let senders = route.sending_domains.join(", ");
        warnings.push(format!(
            "Mail sent from {senders} to the listed domains leaves only through this relay (or another one for the \
             same senders), never directly."
        ));
    } else if route.domains.iter().any(|domain| domain == EVERY_DOMAIN) {
        let warning = "Matches every recipient domain: this relay is used whenever direct delivery cannot connect.";
        warnings.push(warning.to_owned());
    }

    for (pattern, suffix) in route.domains.iter().filter_map(|pattern| Some((pattern, suffix_of(pattern)?))) {
        if route.domains.iter().all(|domain| domain != suffix) {
            warnings.push(format!(
                "{pattern} covers the subdomains of {suffix} only, not {suffix} itself; list {suffix} as well to carry \
                 it."
            ));
        }
    }

    let is_affected = |pattern: &str| route.domains.iter().any(|domain| do_overlap(domain, pattern));
    let policies = routing.policies.iter().filter(|policy| is_strict(policy) && is_affected(&policy.domain_pattern));
    warnings.extend(policies.take(MAX_POLICIES_NAMED).map(|policy| {
        format!(
            "The TLS policy for {} ({}) applies to direct delivery only, not to the hop to this relay: mail for these \
             domains is as protected as the connection to this relay and the relay's own onward delivery. The same \
             holds for MTA-STS and DANE of the destination.",
            policy.domain_pattern,
            policy.level.name()
        )
    }));
    warnings
}
