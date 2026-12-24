use std::fmt::Write;

use eggmail_core::{EmailAddress, ids};
use eggmail_mime::date;
use time::{OffsetDateTime, UtcOffset};

use crate::service::Session;

const ID_LENGTH: usize = 16;

pub(crate) fn build(
    session: &Session,
    host_name: &str,
    recipients: &[EmailAddress],
    received_at: OffsetDateTime,
) -> Vec<u8> {
    let client_name = ascii_token(session.client_name.as_deref().unwrap_or("unknown"));
    let address = session.remote.ip();
    let family = if address.is_ipv6() { "IPv6:" } else { "" };
    let protocol = match (&session.tls, &session.user) {
        (None, None) => "ESMTP",
        (None, Some(_)) => "ESMTPA",
        (Some(_), None) => "ESMTPS",
        (Some(_), Some(_)) => "ESMTPSA",
    };
    let id = ids::compact(ids::new_id());
    let mut header = format!(
        "Received: from {client_name} ([{family}{address}])\r\n\tby {} with {protocol} id {}",
        ascii_token(host_name),
        &id[..ID_LENGTH]
    );
    if let Some(tls) = &session.tls {
        let _ = write!(header, "\r\n\t({} {})", tls.protocol, ascii_token(&tls.cipher_suite));
    }

    if let [recipient] = recipients {
        let _ = write!(header, "\r\n\tfor <{}>", without_delimiters(recipient.as_str()));
    }

    let _ = write!(header, ";\r\n\t{}\r\n", date::format(received_at.to_offset(UtcOffset::UTC)));
    header.into_bytes()
}

fn ascii_token(text: &str) -> String {
    text.chars().map(|c| if is_delimiter(c) || !c.is_ascii() { '_' } else { c }).collect()
}

fn without_delimiters(text: &str) -> String {
    text.chars().map(|c| if is_delimiter(c) { '_' } else { c }).collect()
}

fn is_delimiter(c: char) -> bool {
    c.is_ascii_control() || matches!(c, '(' | ')' | '<' | '>' | ';')
}
