//! Checks what a browser answers when a person registers a passkey or signs in with one (W3C Web Authentication).

mod authenticator_data;
mod cbor;
mod public_key;

use std::error::Error;
use std::fmt;

use aws_lc_rs::constant_time::verify_slices_are_equal;
use aws_lc_rs::digest::{SHA256, digest};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;

pub use self::authenticator_data::AuthenticatorData;
pub use self::cbor::Cbor;
pub use self::public_key::{ALGORITHMS, PublicKey};

const REGISTRATION: &str = "webauthn.create";
const SIGN_IN: &str = "webauthn.get";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasskeyProblem {
    Unreadable,
    OtherPurpose,
    OtherChallenge,
    OtherSite,
    NobodyPresent,
    NotVerified,
    UnknownKeyKind,
    WrongSignature,
    CopiedKey,
}

impl fmt::Display for PasskeyProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unreadable => "the answer of the browser cannot be read",
            Self::OtherPurpose => "the answer belongs to another action",
            Self::OtherChallenge => "the answer belongs to another question",
            Self::OtherSite => "the passkey was used on another site",
            Self::NobodyPresent => "nobody confirmed the use of the passkey",
            Self::NotVerified => "the device did not check who uses the passkey",
            Self::UnknownKeyKind => "the passkey uses a key this server does not know",
            Self::WrongSignature => "the signature of the passkey is wrong",
            Self::CopiedKey => "the counter of the passkey went back, so there may be a copy of it",
        })
    }
}

impl Error for PasskeyProblem {}

#[derive(Debug, Clone, Copy)]
pub struct Site<'a> {
    pub id: &'a str,
    pub origin: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registered {
    pub credential: Vec<u8>,
    pub public_key: Vec<u8>,
    pub sign_count: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct Assertion<'a> {
    pub client_data: &'a [u8],
    pub authenticator_data: &'a [u8],
    pub signature: &'a [u8],
}

#[derive(Debug, Clone, Copy)]
pub struct KnownKey<'a> {
    pub public_key: &'a [u8],
    pub sign_count: u32,
}

#[derive(Deserialize)]
struct ClientData {
    #[serde(rename = "type")]
    purpose: String,
    challenge: String,
    origin: String,
}

impl Site<'_> {
    pub fn check_registration(
        &self,
        challenge: &[u8],
        client_data: &[u8],
        attestation: &[u8],
    ) -> Result<Registered, PasskeyProblem> {
        self.check_client_data(client_data, REGISTRATION, challenge)?;
        let (attestation, _) = Cbor::parse(attestation).ok_or(PasskeyProblem::Unreadable)?;
        let data = attestation.named("authData").and_then(Cbor::as_bytes).ok_or(PasskeyProblem::Unreadable)?;
        let data = self.checked_data(data)?;
        let credential = data.credential.as_ref().ok_or(PasskeyProblem::Unreadable)?;
        PublicKey::parse(credential.public_key).ok_or(PasskeyProblem::UnknownKeyKind)?;
        Ok(Registered {
            credential: credential.id.to_vec(),
            public_key: credential.public_key.to_vec(),
            sign_count: data.sign_count,
        })
    }

    pub fn check_sign_in(
        &self,
        challenge: &[u8],
        assertion: Assertion<'_>,
        key: KnownKey<'_>,
    ) -> Result<u32, PasskeyProblem> {
        self.check_client_data(assertion.client_data, SIGN_IN, challenge)?;
        let data = self.checked_data(assertion.authenticator_data)?;
        let public_key = PublicKey::parse(key.public_key).ok_or(PasskeyProblem::UnknownKeyKind)?;
        let client_hash = digest(&SHA256, assertion.client_data);
        let signed = [assertion.authenticator_data, client_hash.as_ref()].concat();
        if !public_key.verifies(&signed, assertion.signature) {
            return Err(PasskeyProblem::WrongSignature);
        }

        let counts = key.sign_count > 0 || data.sign_count > 0;
        if counts && data.sign_count <= key.sign_count {
            return Err(PasskeyProblem::CopiedKey);
        }

        Ok(data.sign_count)
    }

    fn check_client_data(&self, client_data: &[u8], purpose: &str, challenge: &[u8]) -> Result<(), PasskeyProblem> {
        let data: ClientData = serde_json::from_slice(client_data).map_err(|_| PasskeyProblem::Unreadable)?;
        if data.purpose != purpose {
            return Err(PasskeyProblem::OtherPurpose);
        }

        let answered = URL_SAFE_NO_PAD.decode(data.challenge).map_err(|_| PasskeyProblem::Unreadable)?;
        if challenge.is_empty() || verify_slices_are_equal(&answered, challenge).is_err() {
            return Err(PasskeyProblem::OtherChallenge);
        }

        if data.origin == self.origin { Ok(()) } else { Err(PasskeyProblem::OtherSite) }
    }

    fn checked_data<'a>(&self, data: &'a [u8]) -> Result<AuthenticatorData<'a>, PasskeyProblem> {
        let data = AuthenticatorData::parse(data).ok_or(PasskeyProblem::Unreadable)?;
        if data.rp_id_hash != digest(&SHA256, self.id.as_bytes()).as_ref() {
            return Err(PasskeyProblem::OtherSite);
        }

        if !data.is_user_present {
            return Err(PasskeyProblem::NobodyPresent);
        }

        if data.is_user_verified { Ok(data) } else { Err(PasskeyProblem::NotVerified) }
    }
}
