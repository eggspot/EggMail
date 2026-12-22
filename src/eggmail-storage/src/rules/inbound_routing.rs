use std::collections::HashSet;

use eggmail_core::{EmailAddress, host_names};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::instants;
use crate::records::{
    InboundActionKind, InboundCeilings, InboundDomainSettings, InboundMatchKind, InboundMessageQuery, InboundRoute,
};

pub const MAX_ROUTES_PER_DOMAIN: usize = 100;
pub const MAX_FORWARD_TARGETS: usize = 10;
pub const MAX_LOCAL_PART_LENGTH: usize = 64;
pub const MAX_PAGE_SIZE: usize = 200;
pub const MAX_WILDCARDS: usize = 3;
pub const MAX_ROUTE_NAME_LENGTH: usize = 100;
pub const MAX_RETENTION_DAYS: i64 = 36_500;
pub const MAX_CONFIGURED_MESSAGE_BYTES: i64 = 1 << 30;

const LOCAL_PART_SPECIALS: &str = "!#$%&'+-/=?^_`{|}~.";
const MIN_STORED_BYTES: i64 = 1 << 20;
const MAX_STORED_BYTES: i64 = 1 << 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidInboundField {
    pub field: String,
    pub message: String,
}

impl InvalidInboundField {
    fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self { field: field.into(), message: message.into() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InboundLimits {
    pub max_message_bytes: i64,
    pub max_messages_per_minute: i64,
    pub max_messages_per_minute_per_remote: i64,
    pub max_stored_bytes: i64,
    pub retention_days: i64,
}

impl InboundLimits {
    pub fn new(settings: &InboundDomainSettings, ceilings: &InboundCeilings, server_retention_days: i64) -> Self {
        let within = |value: Option<i64>, ceiling: i64| value.map_or(ceiling, |value| value.min(ceiling));
        Self {
            max_message_bytes: within(settings.max_message_bytes, ceilings.max_message_bytes),
            max_messages_per_minute: within(settings.max_messages_per_minute, ceilings.max_messages_per_minute),
            max_messages_per_minute_per_remote: within(
                settings.max_messages_per_minute_per_remote,
                ceilings.max_messages_per_minute_per_remote,
            ),
            max_stored_bytes: stored_bytes_limit(settings.max_stored_bytes, ceilings.max_stored_bytes_per_domain),
            retention_days: retention_days(
                settings.retention_days,
                server_retention_days,
                ceilings.max_retention_days,
            ),
        }
    }
}

fn stored_bytes_limit(own: Option<i64>, ceiling: i64) -> i64 {
    match own {
        None | Some(0) => ceiling,
        Some(own) if ceiling == 0 => own,
        Some(own) => own.min(ceiling),
    }
}

pub fn retention_days(domain_days: Option<i64>, server_days: i64, ceiling_days: i64) -> i64 {
    let days = domain_days.unwrap_or(server_days);
    if ceiling_days > 0 && (days == 0 || days > ceiling_days) { ceiling_days } else { days }
}

pub fn retention_cutoff(now: OffsetDateTime, retention_days: i64) -> Option<OffsetDateTime> {
    u32::try_from(retention_days).ok().filter(|days| *days > 0).map(|days| instants::days_before(now, days))
}

pub fn forward_key(inbound_message_id: Uuid) -> String {
    format!("inbound:{}", inbound_message_id.simple())
}

pub fn is_postmaster(local_part: &str) -> bool {
    local_part.eq_ignore_ascii_case("postmaster")
}

pub fn match_route<'a>(routes: &'a [InboundRoute], local_part: &str) -> Option<&'a InboundRoute> {
    routes
        .iter()
        .filter(|route| route.enabled && matches(route, local_part))
        .min_by_key(|route| (route.order, route.id))
}

pub fn matches(route: &InboundRoute, local_part: &str) -> bool {
    if route.match_kind == InboundMatchKind::CatchAll {
        return true;
    }

    let Some(pattern) = route.local_part.as_deref().filter(|pattern| !pattern.is_empty()) else {
        return false;
    };
    if local_part.is_empty() {
        return false;
    }

    let matches_pattern = |text: &str| match route.match_kind {
        InboundMatchKind::Wildcard => matches_wildcard(&lower_characters(pattern), &lower_characters(text)),
        _ => text.to_lowercase() == pattern.to_lowercase(),
    };
    let without_tag = local_part.split_once('+').map(|(name, _)| name).filter(|name| !name.is_empty());
    matches_pattern(local_part) || (route.plus_addressing && without_tag.is_some_and(matches_pattern))
}

fn lower_characters(text: &str) -> Vec<char> {
    text.to_lowercase().chars().collect()
}

fn matches_wildcard(pattern: &[char], text: &[char]) -> bool {
    let (mut in_pattern, mut in_text) = (0, 0);
    let mut last_star = None;
    while in_text < text.len() {
        if pattern.get(in_pattern) == Some(&'*') {
            last_star = Some((in_pattern, in_text));
            in_pattern += 1;
        } else if pattern.get(in_pattern) == Some(&text[in_text]) {
            in_pattern += 1;
            in_text += 1;
        } else if let Some((star, matched_until)) = last_star {
            last_star = Some((star, matched_until + 1));
            in_pattern = star + 1;
            in_text = matched_until + 1;
        } else {
            return false;
        }
    }

    pattern[in_pattern..].iter().all(|character| *character == '*')
}

pub fn has_filter(query: &InboundMessageQuery) -> bool {
    let has_text = |text: &Option<String>| text.as_ref().is_some_and(|text| !text.trim().is_empty());
    query.domain_id.is_some()
        || has_text(&query.recipient)
        || has_text(&query.sender)
        || query.subject_contains.as_ref().is_some_and(|text| !text.is_empty())
        || query.route_id.is_some()
        || query.action_kind.is_some()
        || query.action_state.is_some()
        || query.dmarc.is_some()
        || query.dmarc_flagged.is_some()
        || query.from.is_some()
        || query.to.is_some()
}

pub fn validate_settings(
    settings: &InboundDomainSettings,
    ceilings: Option<&InboundCeilings>,
    changed_fields: Option<&[&str]>,
) -> Vec<InvalidInboundField> {
    let mut errors = Vec::new();
    let mut require_range = |field: &str, value: Option<i64>, valid: &dyn Fn(i64) -> bool, message: String| {
        if value.is_some_and(|value| !valid(value)) {
            errors.push(InvalidInboundField::new(field, message));
        }
    };
    require_range(
        "maxMessageBytes",
        settings.max_message_bytes,
        &|bytes| (1024..=MAX_CONFIGURED_MESSAGE_BYTES).contains(&bytes),
        format!("Must be between 1024 and {MAX_CONFIGURED_MESSAGE_BYTES} bytes."),
    );
    require_range(
        "maxMessagesPerMinute",
        settings.max_messages_per_minute,
        &|messages| (1..=100_000).contains(&messages),
        "Must be between 1 and 100000.".to_owned(),
    );
    require_range(
        "maxMessagesPerMinutePerRemote",
        settings.max_messages_per_minute_per_remote,
        &|messages| (1..=10_000).contains(&messages),
        "Must be between 1 and 10000.".to_owned(),
    );
    require_range(
        "maxStoredBytes",
        settings.max_stored_bytes,
        &|bytes| bytes == 0 || (MIN_STORED_BYTES..=MAX_STORED_BYTES).contains(&bytes),
        "Must be 0 (unlimited) or between 1 MiB and 1 PiB.".to_owned(),
    );
    require_range(
        "retentionDays",
        settings.retention_days,
        &|days| (0..=MAX_RETENTION_DAYS).contains(&days),
        format!("Must be between 0 (keep forever) and {MAX_RETENTION_DAYS}."),
    );
    match ceilings {
        Some(ceilings) if errors.is_empty() => exceeded_ceilings(settings, ceilings, changed_fields),
        _ => errors,
    }
}

fn exceeded_ceilings(
    settings: &InboundDomainSettings,
    ceilings: &InboundCeilings,
    changed_fields: Option<&[&str]>,
) -> Vec<InvalidInboundField> {
    let above = |value: Option<i64>, ceiling: i64| value.is_some_and(|value| value > ceiling);
    let above_or_unlimited =
        |value: Option<i64>, ceiling: i64| ceiling > 0 && value.is_some_and(|value| value == 0 || value > ceiling);
    let checks = [
        (
            "maxMessageBytes",
            above(settings.max_message_bytes, ceilings.max_message_bytes),
            format!("At most {} bytes on this server (Inbound:MaxMessageSize).", ceilings.max_message_bytes),
        ),
        (
            "maxMessagesPerMinute",
            above(settings.max_messages_per_minute, ceilings.max_messages_per_minute),
            format!("At most {} on this server (Inbound:MaxMessagesPerMinute).", ceilings.max_messages_per_minute),
        ),
        (
            "maxMessagesPerMinutePerRemote",
            above(settings.max_messages_per_minute_per_remote, ceilings.max_messages_per_minute_per_remote),
            format!(
                "At most {} on this server (Inbound:MaxMessagesPerMinutePerRemote).",
                ceilings.max_messages_per_minute_per_remote
            ),
        ),
        (
            "maxStoredBytes",
            above_or_unlimited(settings.max_stored_bytes, ceilings.max_stored_bytes_per_domain),
            format!(
                "At most {} bytes on this server (Inbound:MaxStoredBytesPerDomain), and not unlimited.",
                ceilings.max_stored_bytes_per_domain
            ),
        ),
        (
            "retentionDays",
            above_or_unlimited(settings.retention_days, ceilings.max_retention_days),
            format!(
                "At most {} days on this server (Inbound:MaxRetentionDays), and not forever.",
                ceilings.max_retention_days
            ),
        ),
    ];
    checks
        .into_iter()
        .filter(|(field, exceeded, _)| *exceeded && changed_fields.is_none_or(|changed| changed.contains(field)))
        .map(|(field, _, message)| InvalidInboundField::new(field, message))
        .collect()
}

pub fn validate_route(
    route: &InboundRoute,
    domain_name: Option<&str>,
    local_inbound_domains: Option<&HashSet<String>>,
) -> Vec<InvalidInboundField> {
    let mut errors = Vec::new();
    if route.name.chars().count() > MAX_ROUTE_NAME_LENGTH || route.name.chars().any(char::is_control) {
        errors.push(InvalidInboundField::new(
            "name",
            format!("At most {MAX_ROUTE_NAME_LENGTH} characters, no control characters."),
        ));
    }

    validate_match(route, &mut errors);
    validate_action(route, domain_name, local_inbound_domains, &mut errors);
    errors
}

fn validate_match(route: &InboundRoute, errors: &mut Vec<InvalidInboundField>) {
    let mut refuse = |field: &str, message: String| errors.push(InvalidInboundField::new(field, message));
    if route.match_kind == InboundMatchKind::CatchAll {
        if route.local_part.is_some() {
            refuse("localPart", "A catch-all route has no local part.".to_owned());
        }

        if route.plus_addressing {
            refuse("plusAddressing", "Plus addressing does not apply to a catch-all route.".to_owned());
        }

        return;
    }

    let Some(local_part) = route.local_part.as_deref().filter(|local_part| !local_part.is_empty()) else {
        refuse("localPart", "Required.".to_owned());
        return;
    };
    if local_part.chars().count() > MAX_LOCAL_PART_LENGTH {
        refuse("localPart", format!("At most {MAX_LOCAL_PART_LENGTH} characters."));
    }

    if local_part != local_part.to_lowercase() {
        refuse("localPart", "Must be lower case (matching ignores case).".to_owned());
    }

    if let Some(refused) = local_part.chars().find(|character| !is_allowed_in_local_part(*character)) {
        refuse("localPart", format!("The character '{refused}' is not allowed in a local part."));
    }

    let stars = local_part.matches('*').count();
    match route.match_kind {
        InboundMatchKind::Wildcard if stars == 0 => {
            refuse("localPart", "A wildcard route needs a '*'; use an address route for an exact match.".to_owned());
        }
        InboundMatchKind::Wildcard if stars > MAX_WILDCARDS => {
            refuse("localPart", format!("At most {MAX_WILDCARDS} '*'."));
        }
        InboundMatchKind::Wildcard if stars == local_part.len() => {
            refuse("localPart", "A pattern of only '*' is a catch-all route.".to_owned());
        }
        InboundMatchKind::Address if stars > 0 => {
            refuse("localPart", "An address route has no '*'; use a wildcard route.".to_owned());
        }
        _ => {}
    }
}

fn is_allowed_in_local_part(character: char) -> bool {
    character == '*'
        || !character.is_ascii()
        || character.is_ascii_alphanumeric()
        || LOCAL_PART_SPECIALS.contains(character)
}

fn validate_action(
    route: &InboundRoute,
    domain_name: Option<&str>,
    local_inbound_domains: Option<&HashSet<String>>,
    errors: &mut Vec<InvalidInboundField>,
) {
    if route.action_kind == InboundActionKind::Webhook {
        if route.webhook_endpoint_id.is_none_or(|id| id.is_nil()) {
            errors.push(InvalidInboundField::new("webhookEndpointId", "Required for a webhook action."));
        }
    } else if route.webhook_endpoint_id.is_some() {
        errors.push(InvalidInboundField::new("webhookEndpointId", "Only a webhook action has an endpoint."));
    }

    if route.action_kind == InboundActionKind::Forward {
        validate_forward_targets(route, domain_name, local_inbound_domains, errors);
    } else if !route.forward_to.is_empty() {
        errors.push(InvalidInboundField::new("forwardTo", "Only a forward action has targets."));
    }
}

fn validate_forward_targets(
    route: &InboundRoute,
    domain_name: Option<&str>,
    local_inbound_domains: Option<&HashSet<String>>,
    errors: &mut Vec<InvalidInboundField>,
) {
    if !(1..=MAX_FORWARD_TARGETS).contains(&route.forward_to.len()) {
        errors.push(InvalidInboundField::new(
            "forwardTo",
            format!("Between 1 and {MAX_FORWARD_TARGETS} addresses."),
        ));
        return;
    }

    let own_domain = domain_name.map(ascii_domain);
    let mut seen = HashSet::new();
    for (index, target) in route.forward_to.iter().enumerate() {
        let problem = match EmailAddress::parse(target, true).ok().filter(|address| !address.is_null()) {
            None => Some("Not a valid address."),
            Some(address) => {
                let domain = ascii_domain(address.domain());
                if !seen.insert(format!("{}@{domain}", address.local_part().to_lowercase())) {
                    Some("Listed twice.")
                } else if own_domain.as_ref() == Some(&domain) {
                    Some("A route cannot forward to its own domain: the forward would come straight back.")
                } else if local_inbound_domains.is_some_and(|domains| domains.contains(&domain)) {
                    Some(
                        "This server receives mail for that domain: the forward would loop. Use an address at \
                         another mail provider.",
                    )
                } else {
                    None
                }
            }
        };
        if let Some(message) = problem {
            errors.push(InvalidInboundField::new(format!("forwardTo[{index}]"), message));
        }
    }
}

pub fn forward_target_domains(route: &InboundRoute) -> Vec<String> {
    let mut domains = Vec::new();
    for address in route.forward_to.iter().filter_map(|target| EmailAddress::parse(target, true).ok()) {
        let domain = ascii_domain(address.domain());
        if !address.is_null() && !domains.contains(&domain) {
            domains.push(domain);
        }
    }

    domains
}

pub fn ascii_domain(domain: &str) -> String {
    host_names::normalize(domain).unwrap_or_else(|| domain.trim_end_matches('.').to_lowercase())
}
