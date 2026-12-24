use std::error::Error;
use std::fmt;

use crate::dmarc::{DkimOutcome, DmarcEvaluation};
use crate::spf::{SpfIdentity, SpfStatus};

const MAX_LINE_LENGTH: usize = 78;
const CLAUSE_BREAK: &str = ";\r\n\t";
const FOLD: &str = "\r\n\t  ";
const CLAUSE_INDENT: usize = 1;
const FOLD_INDENT: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AuthenticationResults {
    pub authserv_id: String,
    pub version: Option<u16>,
    pub results: Vec<MethodResult>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MethodResult {
    pub method: String,
    pub method_version: Option<u16>,
    pub result: String,
    pub reason: Option<String>,
    pub comment: Option<String>,
    pub properties: Vec<ResultProperty>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ResultProperty {
    pub category: String,
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidKeyword(pub String);

impl AuthenticationResults {
    pub fn new(authserv_id: &str) -> Self {
        Self { authserv_id: authserv_id.trim().to_owned(), ..Self::default() }
    }

    pub fn for_method(&self, method: &str) -> impl Iterator<Item = &MethodResult> {
        self.results.iter().filter(move |result| result.method.eq_ignore_ascii_case(method))
    }

    pub fn to_field_body(&self) -> String {
        let mut body = format_value(&self.authserv_id);
        if let Some(version) = self.version {
            body.push_str(&format!(" {version}"));
        }

        if self.results.is_empty() {
            body.push_str("; none");
        }

        for result in &self.results {
            body.push_str(CLAUSE_BREAK);
            result.write_folded(&mut body);
        }

        body
    }

    pub(crate) fn words(&self) -> Vec<String> {
        let mut server = vec![format_value(&self.authserv_id)];
        server.extend(self.version.map(|version| version.to_string()));
        let mut clauses = vec![server];
        clauses.extend(self.results.iter().map(MethodResult::words));
        if self.results.is_empty() {
            clauses.push(vec!["none".to_owned()]);
        }

        let last = clauses.len() - 1;
        for word in clauses[..last].iter_mut().filter_map(|clause| clause.last_mut()) {
            word.push(';');
        }

        clauses.concat()
    }
}

impl MethodResult {
    pub fn new(method: &str, result: &str) -> Result<Self, InvalidKeyword> {
        Ok(Self::known(&checked_keyword(method, "")?, &checked_keyword(result, "")?))
    }

    pub fn for_spf(status: SpfStatus, identity: SpfIdentity, checked: &str) -> Self {
        let property = match identity {
            SpfIdentity::MailFrom => "mailfrom",
            SpfIdentity::Helo => "helo",
        };
        Self::known("spf", status.name()).with_known("smtp", property, checked)
    }

    pub fn for_dkim(outcome: &DkimOutcome) -> Self {
        let result = Self::known("dkim", if outcome.has_passed { "pass" } else { "fail" });
        let result = result.with_known("header", "d", &outcome.domain);
        match outcome.selector.as_deref().filter(|selector| !selector.is_empty()) {
            Some(selector) => result.with_known("header", "s", selector),
            None => result,
        }
    }

    pub fn for_dmarc(evaluation: &DmarcEvaluation) -> Self {
        let result = Self::known("dmarc", evaluation.status.name());
        let result = result.with_known("header", "from", &evaluation.from_domain);
        match &evaluation.record {
            Some(record) => result.with_comment(&format!(
                "p={} sp={} dis={}",
                record.policy.name().to_ascii_uppercase(),
                record.policy_for_subdomains().name().to_ascii_uppercase(),
                evaluation.disposition.name().to_ascii_uppercase()
            )),
            None => result,
        }
    }

    pub(crate) fn known(method: &str, result: &str) -> Self {
        Self {
            method: method.to_owned(),
            method_version: None,
            result: result.to_owned(),
            reason: None,
            comment: None,
            properties: Vec::new(),
        }
    }

    pub(crate) fn with_known(mut self, category: &str, name: &str, value: &str) -> Self {
        self.properties.push(ResultProperty::known(category, name, value));
        self
    }

    pub fn with_property(mut self, category: &str, name: &str, value: &str) -> Result<Self, InvalidKeyword> {
        let (category, name) = (checked_keyword(category, "")?, checked_keyword(name, "_")?);
        self.properties.push(ResultProperty::known(&category, &name, value));
        Ok(self)
    }

    pub fn with_reason(mut self, reason: &str) -> Self {
        self.reason = Some(reason.to_owned());
        self
    }

    pub fn with_comment(mut self, comment: &str) -> Self {
        self.comment = Some(comment.to_owned());
        self
    }

    pub fn property(&self, category: &str, name: &str) -> Option<&str> {
        self.properties
            .iter()
            .find(|property| {
                property.category.eq_ignore_ascii_case(category) && property.name.eq_ignore_ascii_case(name)
            })
            .map(|property| property.value.as_str())
    }

    fn words(&self) -> Vec<String> {
        let mut words = vec![match self.method_version {
            Some(version) => format!("{}/{version}={}", self.method, self.result),
            None => format!("{}={}", self.method, self.result),
        }];
        words.extend(self.comment.as_deref().map(comment_words).unwrap_or_default());
        words.extend(self.reason.iter().map(|reason| format!("reason={}", format_value(reason))));
        words.extend(self.properties.iter().map(ToString::to_string));
        words
    }

    fn write_folded(&self, body: &mut String) {
        let mut column = CLAUSE_INDENT;
        for (index, word) in self.words().iter().enumerate() {
            if index > 0 && column + 1 + word.len() > MAX_LINE_LENGTH {
                body.push_str(FOLD);
                column = FOLD_INDENT;
            } else if index > 0 {
                body.push(' ');
                column += 1;
            }

            body.push_str(word);
            column += word.len();
        }
    }
}

impl fmt::Display for MethodResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.words().join(" "))
    }
}

impl ResultProperty {
    pub(crate) fn known(category: &str, name: &str, value: &str) -> Self {
        Self { category: category.to_owned(), name: name.to_owned(), value: value.to_owned() }
    }
}

impl fmt::Display for ResultProperty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}={}", self.category, self.name, format_value(&self.value))
    }
}

pub fn format_value(value: &str) -> String {
    let plain = printable_ascii(value);
    if is_token(&plain) || is_address_or_domain(&plain) {
        return plain;
    }

    format!("\"{}\"", with_escapes(&plain, "\"\\"))
}

fn comment_words(comment: &str) -> Vec<String> {
    let escaped = with_escapes(&printable_ascii(comment), "()\\");
    let mut words: Vec<String> = escaped.split(' ').filter(|word| !word.is_empty()).map(str::to_owned).collect();
    if let Some(first) = words.first_mut() {
        first.insert(0, '(');
    }

    if let Some(last) = words.last_mut() {
        last.push(')');
    }

    words
}

fn printable_ascii(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            ' '..='~' => c,
            _ if c.is_control() => ' ',
            _ => '?',
        })
        .collect()
}

fn with_escapes(text: &str, escaped: &str) -> String {
    let mut result = String::with_capacity(text.len() + 2);
    for c in text.chars() {
        if escaped.contains(c) {
            result.push('\\');
        }

        result.push(c);
    }

    result
}

fn checked_keyword(keyword: &str, also_allowed: &str) -> Result<String, InvalidKeyword> {
    let is_valid = keyword.starts_with(|c: char| c.is_ascii_alphanumeric())
        && keyword.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || also_allowed.contains(c));
    if is_valid { Ok(keyword.to_ascii_lowercase()) } else { Err(InvalidKeyword(keyword.to_owned())) }
}

fn is_token(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?=".contains(&b))
}

fn is_address_or_domain(text: &str) -> bool {
    let (local, domain) = text.rsplit_once('@').unwrap_or(("", text));
    (local.is_empty() || local.split('.').all(is_atom))
        && domain
            .split('.')
            .all(|label| !label.is_empty() && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

fn is_atom(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~".contains(&b))
}

impl fmt::Display for InvalidKeyword {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "'{}' is not a keyword of an Authentication-Results field", self.0)
    }
}

impl Error for InvalidKeyword {}
