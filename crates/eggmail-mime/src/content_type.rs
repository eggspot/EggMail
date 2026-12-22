use std::fmt;

use crate::anomalies::MimeAnomalies;
use crate::error::MimeError;
use crate::field_scanner::{is_token, read_token, skip_cfws};
use crate::limits::MimeLimits;
use crate::parameters::{ParameterList, append_parameter};

const MAX_TOKEN_LENGTH: usize = 127;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentType {
    media_type: String,
    subtype: String,
    parameters: ParameterList,
    anomalies: MimeAnomalies,
}

impl ContentType {
    pub fn new(media_type: &str, subtype: &str) -> Result<Self, MimeError> {
        for token in [media_type, subtype] {
            if token.len() > MAX_TOKEN_LENGTH || !is_token(token) {
                return Err(MimeError::cannot_build(format!("Not an RFC 2045 token: {token}")));
            }
        }

        Ok(Self::bare(&media_type.to_lowercase(), &subtype.to_lowercase(), MimeAnomalies::NONE))
    }

    pub fn text_plain() -> Self {
        Self::bare("text", "plain", MimeAnomalies::NONE)
    }

    pub fn embedded_message() -> Self {
        Self::bare("message", "rfc822", MimeAnomalies::NONE)
    }

    fn unparsable() -> Self {
        Self::bare("application", "octet-stream", MimeAnomalies::INVALID_CONTENT_TYPE)
    }

    fn bare(media_type: &str, subtype: &str, anomalies: MimeAnomalies) -> Self {
        Self {
            media_type: media_type.to_owned(),
            subtype: subtype.to_owned(),
            parameters: ParameterList::default(),
            anomalies,
        }
    }

    pub fn parse(value: &str) -> Self {
        Self::parse_with(value, &MimeLimits::default())
    }

    pub fn parse_with(value: &str, limits: &MimeLimits) -> Self {
        if value.trim().is_empty() {
            return Self::text_plain();
        }

        let (media_type, pos) = read_token(value, skip_cfws(value, 0));
        let slash = skip_cfws(value, pos);
        if media_type.is_empty() || value.as_bytes().get(slash) != Some(&b'/') {
            return Self::unparsable();
        }

        let (subtype, pos) = read_token(value, skip_cfws(value, slash + 1));
        if subtype.is_empty() || media_type.len() > MAX_TOKEN_LENGTH || subtype.len() > MAX_TOKEN_LENGTH {
            return Self::unparsable();
        }

        let mut anomalies = MimeAnomalies::NONE;
        let parameters = ParameterList::parse(value, pos, limits, &mut anomalies);
        Self { media_type: media_type.to_lowercase(), subtype: subtype.to_lowercase(), parameters, anomalies }
    }

    pub fn media_type(&self) -> &str {
        &self.media_type
    }

    pub fn subtype(&self) -> &str {
        &self.subtype
    }

    pub fn parameters(&self) -> &ParameterList {
        &self.parameters
    }

    pub fn anomalies(&self) -> MimeAnomalies {
        self.anomalies
    }

    pub fn mime_type(&self) -> String {
        format!("{}/{}", self.media_type, self.subtype)
    }

    pub fn is_multipart(&self) -> bool {
        self.media_type == "multipart"
    }

    pub fn is_text(&self) -> bool {
        self.media_type == "text"
    }

    pub fn is_message(&self) -> bool {
        self.media_type == "message"
    }

    pub fn is_embedded_message(&self) -> bool {
        self.is_message() && matches!(self.subtype.as_str(), "rfc822" | "global")
    }

    pub fn is_global_message(&self) -> bool {
        self.is_message() && (self.subtype == "global" || self.subtype.starts_with("global-"))
    }

    pub fn boundary(&self) -> Option<&str> {
        self.parameters.get("boundary")
    }

    pub fn charset(&self) -> Option<String> {
        self.parameters.get("charset").map(|charset| charset.trim().to_lowercase())
    }

    pub fn name(&self) -> Option<&str> {
        self.parameters.get("name")
    }

    pub fn matches(&self, media_type: &str, subtype: &str) -> bool {
        self.media_type.eq_ignore_ascii_case(media_type)
            && (subtype == "*" || self.subtype.eq_ignore_ascii_case(subtype))
    }
}

impl fmt::Display for ContentType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut value = self.mime_type();
        for parameter in &self.parameters {
            append_parameter(&mut value, &parameter.name, &parameter.value);
        }

        f.write_str(&value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentDisposition {
    disposition: String,
    parameters: ParameterList,
}

impl ContentDisposition {
    pub fn parse(value: &str, limits: &MimeLimits) -> Option<Self> {
        let (disposition, pos) = read_token(value, skip_cfws(value, 0));
        if disposition.is_empty() {
            return None;
        }

        let parameters = ParameterList::parse(value, pos, limits, &mut MimeAnomalies::default());
        Some(Self { disposition: disposition.to_lowercase(), parameters })
    }

    pub fn disposition(&self) -> &str {
        &self.disposition
    }

    pub fn parameters(&self) -> &ParameterList {
        &self.parameters
    }

    pub fn is_attachment(&self) -> bool {
        self.disposition == "attachment"
    }

    pub fn is_inline(&self) -> bool {
        self.disposition == "inline"
    }

    pub fn file_name(&self) -> Option<&str> {
        self.parameters.get("filename")
    }

    pub fn size(&self) -> Option<u64> {
        let size = self.parameters.get("size")?;
        size.bytes().all(|b| b.is_ascii_digit()).then(|| size.parse().ok()).flatten()
    }
}
