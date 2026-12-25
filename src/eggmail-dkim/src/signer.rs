use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::Clock;

use crate::canonicalization::{Canonicalization, LineEnding};
use crate::error::DkimError;
use crate::hashing::{BodyHash, Sha256Sink};
use crate::header_fields::HeaderFields;
use crate::names::{is_identity_within, is_valid_domain, is_valid_selector};
use crate::signature::MAX_SIGNED_HEADER_NAMES;
use crate::signature_writer::SignatureWriter;
use crate::signing_key::{AnyKey, CompanionKey, SigningKey};
use crate::tag_values::encode_quoted_printable;

pub const DEFAULT_SIGNED_HEADERS: [&str; 20] = [
    "From",
    "To",
    "Cc",
    "Subject",
    "Date",
    "Message-ID",
    "Reply-To",
    "In-Reply-To",
    "References",
    "MIME-Version",
    "Content-Type",
    "Content-Transfer-Encoding",
    "List-Id",
    "List-Help",
    "List-Unsubscribe",
    "List-Unsubscribe-Post",
    "List-Subscribe",
    "List-Post",
    "List-Owner",
    "List-Archive",
];
pub const MAX_HEADER_COUNT: usize = 1024;
pub const SIGNATURE_START_ROOM: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignerOptions {
    pub domain: String,
    pub selector: String,
    pub header_canonicalization: Canonicalization,
    pub body_canonicalization: Canonicalization,
    pub signed_headers: Vec<String>,
    pub oversigns: bool,
    pub lifetime: Option<Duration>,
    pub identity: Option<String>,
    pub includes_timestamp: bool,
}

impl SignerOptions {
    pub fn new(domain: &str, selector: &str) -> Self {
        Self {
            domain: domain.to_owned(),
            selector: selector.to_owned(),
            header_canonicalization: Canonicalization::Relaxed,
            body_canonicalization: Canonicalization::Relaxed,
            signed_headers: DEFAULT_SIGNED_HEADERS.map(str::to_owned).to_vec(),
            oversigns: true,
            lifetime: None,
            identity: None,
            includes_timestamp: true,
        }
    }
}

#[derive(Clone)]
pub struct DkimSigner {
    key: AnyKey,
    clock: Arc<dyn Clock>,
    options: SignerOptions,
    companion: Option<Arc<DkimSigner>>,
}

impl DkimSigner {
    pub fn new(options: SignerOptions, key: SigningKey, clock: Arc<dyn Clock>) -> Result<Self, DkimError> {
        Self::with_key(options, AnyKey::Rsa(key), clock)
    }

    pub fn of_companion(options: SignerOptions, key: CompanionKey, clock: Arc<dyn Clock>) -> Result<Self, DkimError> {
        Self::with_key(options, AnyKey::Ed25519(key), clock)
    }

    fn with_key(options: SignerOptions, key: AnyKey, clock: Arc<dyn Clock>) -> Result<Self, DkimError> {
        let domain = options.domain.trim().trim_end_matches('.').to_ascii_lowercase();
        if !is_valid_domain(&domain) {
            return Err(DkimError::InvalidDomain);
        }

        if !is_valid_selector(&options.selector) {
            return Err(DkimError::InvalidSelector);
        }

        if options.lifetime.is_some_and(|lifetime| lifetime.as_secs() == 0) {
            return Err(DkimError::InvalidLifetime);
        }

        if options.identity.as_deref().is_some_and(|identity| !is_identity_within(identity, &domain)) {
            return Err(DkimError::InvalidIdentity);
        }

        let signed_headers = header_names_to_sign(&options.signed_headers)?;
        Ok(Self { key, clock, options: SignerOptions { domain, signed_headers, ..options }, companion: None })
    }

    #[must_use]
    pub fn together_with(self, companion: Self) -> Self {
        Self { companion: Some(Arc::new(companion)), ..self }
    }

    pub fn domain(&self) -> &str {
        &self.options.domain
    }

    pub fn selector(&self) -> &str {
        &self.options.selector
    }

    pub fn signature_of(&self, message: &[u8]) -> Result<Vec<u8>, DkimError> {
        let headers = HeaderFields::parse(message, MAX_HEADER_COUNT).map_err(|_| DkimError::TooManyHeaders)?;
        let mut fields = self.signature_field(&headers, "DKIM-Signature", "v=1;")?;
        if let Some(companion) = &self.companion {
            fields.extend(companion.signature_field(&headers, "DKIM-Signature", "v=1;")?);
        }

        Ok(fields)
    }

    pub fn signature_field(
        &self,
        headers: &HeaderFields<'_>,
        field_name: &str,
        first_tag: &str,
    ) -> Result<Vec<u8>, DkimError> {
        if headers.count_of("From") == 0 {
            return Err(DkimError::MissingFrom);
        }

        let body_hash = BodyHash::of(headers.body(), self.options.body_canonicalization, None);
        let mut header_hash = Sha256Sink::default();
        let listed_names = self.hash_signed_headers(headers, &mut header_hash)?;

        let mut writer = SignatureWriter::starting_with(field_name);
        writer.token(first_tag);
        self.write_leading_tags(&mut writer);
        write_header_list(&mut writer, &listed_names);
        writer.token("bh=");
        writer.base64(&STANDARD.encode(body_hash.digest));
        writer.end_tag();
        writer.token_with_room_after("b=", SIGNATURE_START_ROOM);

        self.options.header_canonicalization.write_header(writer.as_bytes(), LineEnding::None, &mut header_hash);
        let signature = self.key.sign(&header_hash.finish())?;
        writer.base64(&STANDARD.encode(signature));
        Ok(writer.finish())
    }

    fn hash_signed_headers(&self, headers: &HeaderFields<'_>, hash: &mut Sha256Sink) -> Result<Vec<&str>, DkimError> {
        let mut listed = Vec::with_capacity(self.options.signed_headers.len() * 2);
        for name in &self.options.signed_headers {
            for field in headers.fields().iter().rev().filter(|field| field.is_named(name)) {
                self.options.header_canonicalization.write_header(field.raw(), LineEnding::Crlf, hash);
                listed.push(name.as_str());
            }

            if self.options.oversigns {
                listed.push(name);
            }
        }

        if listed.len() > MAX_SIGNED_HEADER_NAMES { Err(DkimError::TooManySignedHeaders) } else { Ok(listed) }
    }

    fn write_leading_tags(&self, writer: &mut SignatureWriter) {
        let options = &self.options;
        writer.token(&format!("a={};", self.key.algorithm()));
        writer.token(&format!("c={}/{};", options.header_canonicalization, options.body_canonicalization));
        writer.token(&format!("d={};", options.domain));
        writer.token(&format!("s={};", options.selector));
        let now = self.clock.now().unix_timestamp();
        if options.includes_timestamp {
            writer.token(&format!("t={now};"));
        }

        if let Some(lifetime) = options.lifetime {
            writer.token(&format!("x={};", now.saturating_add_unsigned(lifetime.as_secs())));
        }

        if let Some(identity) = &options.identity {
            writer.token(&format!("i={};", encode_quoted_printable(identity)));
        }
    }
}

fn header_names_to_sign(requested: &[String]) -> Result<Vec<String>, DkimError> {
    let from = requested.iter().map(|name| name.trim()).find(|name| name.eq_ignore_ascii_case("From"));
    let mut names = vec![from.unwrap_or("From").to_owned()];
    for requested_name in requested {
        let name = requested_name.trim();
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b':' | b';')) {
            return Err(DkimError::InvalidHeaderName(requested_name.clone()));
        }

        if !names.iter().any(|known| known.eq_ignore_ascii_case(name)) {
            names.push(name.to_owned());
        }
    }

    Ok(names)
}

fn write_header_list(writer: &mut SignatureWriter, names: &[&str]) {
    writer.token("h=");
    for (index, name) in names.iter().enumerate() {
        if index + 1 < names.len() {
            writer.unbroken(&format!("{name}:"));
        } else {
            writer.unbroken(name);
        }
    }

    writer.end_tag();
}
