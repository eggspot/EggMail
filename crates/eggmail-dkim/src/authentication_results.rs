use crate::result::{DkimResult, DkimStatus};

impl DkimStatus {
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Neutral => "neutral",
            Self::TempError => "temperror",
            Self::PermError => "permerror",
        }
    }
}

pub fn format_all(results: &[DkimResult]) -> Vec<String> {
    if results.is_empty() { vec!["dkim=none".to_owned()] } else { results.iter().map(format).collect() }
}

pub fn format(result: &DkimResult) -> String {
    let mut text = format!("dkim={}", result.status.name());
    match result.status {
        DkimStatus::None => {}
        DkimStatus::Pass => {
            let notes = notes(result);
            if !notes.is_empty() {
                text.push_str(&format!(" ({})", notes.join("; ")));
            }
        }
        _ if result.reason.is_empty() => {}
        _ => text.push_str(&format!(" reason={}", quote(&result.reason))),
    }

    let identity = result.identity.as_deref().map(identity_value);
    let properties = [
        ("d", result.domain.as_deref()),
        ("i", identity.as_deref()),
        ("s", result.selector.as_deref()),
        ("b", result.signature_prefix.as_deref()),
    ];
    for (name, value) in properties {
        if let Some(value) = value {
            text.push_str(&format!(" header.{name}={value}"));
        }
    }

    text
}

fn notes(result: &DkimResult) -> Vec<String> {
    let mut notes: Vec<String> = result.key_bits.iter().map(|bits| format!("{bits}-bit key")).collect();
    let flags = [
        (result.has_weak_key, "weak key"),
        (result.has_testing_key, "testing mode"),
        (result.has_body_length_limit, "l= tag present"),
    ];
    notes.extend(flags.iter().filter(|(is_set, _)| *is_set).map(|(_, note)| (*note).to_owned()));
    notes
}

fn identity_value(identity: &str) -> String {
    let is_plain = identity.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_@+".contains(&b));
    if is_plain { identity.to_owned() } else { quote(identity) }
}

fn quote(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for character in text.chars() {
        match character {
            '"' | '\\' => quoted.extend(['\\', character]),
            ' '..='~' => quoted.push(character),
            _ => quoted.push(' '),
        }
    }

    quoted.push('"');
    quoted
}
