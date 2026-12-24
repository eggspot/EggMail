#[cfg(test)]
mod tests;

use aws_lc_rs::constant_time::verify_slices_are_equal;
use aws_lc_rs::hmac::{self, HMAC_SHA256};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use url::{Position, Url};
use uuid::Uuid;

use crate::security::api_keys::random_text;

const SECRET_BYTES: usize = 32;
const SECRET_CHARS: usize = 43;
const LONGEST_PAGE: usize = 2000;
const START_PAGE: &str = "/";
const STAYING: &str = "stay";
const COMPANY: &str = "c-";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInAttempt {
    secret: String,
    page: LocalPage,
    wants_to_stay: bool,
    company: Option<Uuid>,
}

impl SignInAttempt {
    pub fn new(page: LocalPage, wants_to_stay: bool, company: Option<Uuid>) -> Self {
        Self { secret: random_text::<SECRET_BYTES>(), page, wants_to_stay, company }
    }

    pub fn of_cookie(cookie: &str) -> Option<Self> {
        let (secret, rest) = cookie.split_once('.')?;
        let mut parts = rest.split('.');
        let page = parts.next()?;
        let (mut wants_to_stay, mut company) = (false, None);
        for part in parts {
            match part.strip_prefix(COMPANY) {
                Some(id) => company = Some(Uuid::try_parse(id).ok()?),
                None if part == STAYING => wants_to_stay = true,
                None => return None,
            }
        }

        let page = String::from_utf8(URL_SAFE_NO_PAD.decode(page).ok()?).ok()?;
        let page = LocalPage::parse(&page)?;
        (secret.len() == SECRET_CHARS).then(|| Self { secret: secret.to_owned(), page, wants_to_stay, company })
    }

    pub fn to_cookie(&self) -> String {
        let staying = if self.wants_to_stay { format!(".{STAYING}") } else { String::new() };
        let company = self.company.map(|id| format!(".{COMPANY}{}", id.simple())).unwrap_or_default();
        format!("{}.{}{staying}{company}", self.secret, URL_SAFE_NO_PAD.encode(self.page.as_str()))
    }

    pub fn wants_to_stay(&self) -> bool {
        self.wants_to_stay
    }

    pub fn company(&self) -> Option<Uuid> {
        self.company
    }

    pub fn page(&self) -> &LocalPage {
        &self.page
    }

    pub fn state(&self) -> String {
        self.derived("state")
    }

    pub fn is_state(&self, state: &str) -> bool {
        verify_slices_are_equal(state.as_bytes(), self.state().as_bytes()).is_ok()
    }

    pub fn nonce(&self) -> String {
        self.derived("nonce")
    }

    pub fn code_verifier(&self) -> String {
        self.derived("code verifier")
    }

    fn derived(&self, purpose: &str) -> String {
        let key = hmac::Key::new(HMAC_SHA256, self.secret.as_bytes());
        URL_SAFE_NO_PAD.encode(hmac::sign(&key, purpose.as_bytes()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPage(String);

impl Default for LocalPage {
    fn default() -> Self {
        Self(START_PAGE.to_owned())
    }
}

impl LocalPage {
    pub fn parse(text: &str) -> Option<Self> {
        let here = this_server();
        let url = here.join(text).ok().filter(|url| url.origin() == here.origin())?;
        let page = &url[Position::BeforePath..];
        let is_usable = text.starts_with('/') && !page.starts_with("//") && page.len() <= LONGEST_PAGE;
        is_usable.then(|| Self(page.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn with_query(&self, name: &str, value: &str) -> String {
        let mut url = this_server().join(&self.0).expect("a page was checked when it was parsed");
        url.query_pairs_mut().append_pair(name, value);
        url[Position::BeforePath..].to_owned()
    }
}

fn this_server() -> Url {
    Url::parse("http://localhost/").expect("a plain address")
}
