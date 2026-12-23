use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::{hmac, rand};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

const ID_BYTES: usize = 6;
const SECRET_BYTES: usize = 32;
const ID_LENGTH: usize = 8;
const SECRET_LENGTH: usize = 43;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    Tenant,
    Admin,
    Person,
    Agent,
    AgentAccess,
    AgentRefresh,
    LinkedServer,
}

impl KeyKind {
    const ALL: [Self; 7] = [
        Self::Tenant,
        Self::Admin,
        Self::Person,
        Self::Agent,
        Self::AgentAccess,
        Self::AgentRefresh,
        Self::LinkedServer,
    ];

    fn prefix(self) -> &'static str {
        match self {
            Self::Tenant => "egm_",
            Self::Admin => "egma_",
            Self::Person => "egmt_",
            Self::Agent => "egmk_",
            Self::AgentAccess => "egmo_",
            Self::AgentRefresh => "egmr_",
            Self::LinkedServer => "egml_",
        }
    }

    pub fn of_token(token: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| token.strip_prefix(kind.prefix()).is_some_and(has_form_of_key))
    }
}

pub struct NewApiKey {
    pub token: String,
    pub display_prefix: String,
    pub digest: Vec<u8>,
}

pub fn generate(kind: KeyKind) -> NewApiKey {
    let display_prefix = format!("{}{}", kind.prefix(), random_text::<ID_BYTES>());
    let token = format!("{display_prefix}_{}", random_text::<SECRET_BYTES>());
    NewApiKey { digest: digest_of(&token), token, display_prefix }
}

pub fn derived(kind: KeyKind, secret: &[u8], from: &str) -> NewApiKey {
    let derive = |purpose: &str| {
        let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
        URL_SAFE_NO_PAD.encode(hmac::sign(&key, format!("{purpose}\n{from}").as_bytes()))
    };
    let display_prefix = format!("{}{}", kind.prefix(), &derive("id")[..ID_LENGTH]);
    let token = format!("{display_prefix}_{}", derive("secret"));
    NewApiKey { digest: digest_of(&token), token, display_prefix }
}

pub fn digest_of(token: &str) -> Vec<u8> {
    digest(&SHA256, token.as_bytes()).as_ref().to_vec()
}

fn has_form_of_key(rest: &str) -> bool {
    let is_key_text = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
    rest.len() == ID_LENGTH + 1 + SECRET_LENGTH
        && rest.as_bytes()[ID_LENGTH] == b'_'
        && rest.bytes().all(is_key_text)
}

pub(crate) fn random_text<const BYTES: usize>() -> String {
    let mut bytes = [0; BYTES];
    rand::fill(&mut bytes).expect("the operating system provides random bytes");
    URL_SAFE_NO_PAD.encode(bytes)
}
