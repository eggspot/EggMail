#[cfg(test)]
mod tests;

use std::fmt;

use aws_lc_rs::constant_time::verify_slices_are_equal;
use aws_lc_rs::signature::{
    ECDSA_P256_SHA256_FIXED, ECDSA_P384_SHA384_FIXED, ED25519, RSA_PKCS1_2048_8192_SHA256, RSA_PKCS1_2048_8192_SHA384,
    RSA_PKCS1_2048_8192_SHA512, RSA_PSS_2048_8192_SHA256, RSA_PSS_2048_8192_SHA384, RSA_PSS_2048_8192_SHA512,
    RsaParameters, RsaPublicKeyComponents, UnparsedPublicKey, VerificationAlgorithm,
};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

const ALGORITHMS: [&str; 9] = ["RS256", "RS384", "RS512", "PS256", "PS384", "PS512", "ES256", "ES384", "EdDSA"];
const CLOCK_DIFFERENCE_SECONDS: f64 = 60.0;
const LONGEST_SUBJECT: usize = 255;
const UNCOMPRESSED_POINT: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TokenProblem {
    UnknownKey,
    Invalid(&'static str),
}

impl fmt::Display for TokenProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownKey => f.write_str("is signed with a key the service does not publish"),
            Self::Invalid(problem) => f.write_str(problem),
        }
    }
}

pub(super) struct Expected<'a> {
    pub(super) issuer: &'a str,
    pub(super) client_id: &'a str,
    pub(super) nonce: &'a str,
    pub(super) now: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PublicKey {
    Rsa { modulus: Vec<u8>, exponent: Vec<u8> },
    P256(Vec<u8>),
    P384(Vec<u8>),
    Ed25519(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ProviderKey {
    id: Option<String>,
    algorithm: Option<String>,
    key: PublicKey,
}

#[derive(Deserialize)]
struct KeySet {
    keys: Vec<Value>,
}

#[derive(Deserialize)]
struct PublishedKey {
    kty: String,
    kid: Option<String>,
    #[serde(rename = "use")]
    purpose: Option<String>,
    alg: Option<String>,
    crv: Option<String>,
    n: Option<String>,
    e: Option<String>,
    x: Option<String>,
    y: Option<String>,
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: Option<String>,
    crit: Option<Value>,
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    aud: Audience,
    azp: Option<String>,
    exp: f64,
    iat: f64,
    nonce: Option<String>,
    email: Option<String>,
    email_verified: Option<Value>,
    preferred_username: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedInPerson {
    pub subject: String,
    pub address: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Several(Vec<String>),
}

impl Audience {
    fn includes(&self, client_id: &str) -> bool {
        match self {
            Self::One(audience) => audience == client_id,
            Self::Several(audiences) => audiences.iter().any(|audience| audience == client_id),
        }
    }

    fn has_others(&self) -> bool {
        matches!(self, Self::Several(audiences) if audiences.len() > 1)
    }
}

pub(super) fn keys_of(document: &[u8]) -> Vec<ProviderKey> {
    let published = serde_json::from_slice::<KeySet>(document).map(|set| set.keys).unwrap_or_default();
    let published = published.into_iter().filter_map(|key| serde_json::from_value(key).ok());
    published.filter_map(ProviderKey::of_published).collect()
}

pub(super) fn person_of(
    token: &str,
    keys: &[ProviderKey],
    expected: &Expected<'_>,
) -> Result<SignedInPerson, TokenProblem> {
    let malformed = || TokenProblem::Invalid("is malformed");
    let (signed, signature) = token.rsplit_once('.').ok_or_else(malformed)?;
    let (header, claims) = signed.split_once('.').ok_or_else(malformed)?;
    let header = decoded::<Header>(header).ok_or_else(malformed)?;
    let signature = URL_SAFE_NO_PAD.decode(signature).map_err(|_| malformed())?;
    if header.crit.is_some() {
        return Err(TokenProblem::Invalid("asks for an extension this server does not know"));
    }

    if !ALGORITHMS.contains(&header.alg.as_str()) {
        return Err(TokenProblem::Invalid("is not signed with a supported algorithm"));
    }

    let mut candidates = keys.iter().filter(|key| key.may_have_signed(&header)).peekable();
    if candidates.peek().is_none() {
        return Err(TokenProblem::UnknownKey);
    }

    if !candidates.any(|key| key.has_signed(&header.alg, signed.as_bytes(), &signature)) {
        return Err(TokenProblem::Invalid("has a wrong signature"));
    }

    let claims = decoded::<Claims>(claims).ok_or_else(malformed)?;
    claims.check(expected)?;
    let address = claims.address();
    Ok(SignedInPerson { subject: claims.sub, address })
}

impl Claims {
    fn address(&self) -> Option<String> {
        let is_unverified = self.email_verified.as_ref().is_some_and(|value| *value == false || *value == "false");
        let address = match &self.email {
            Some(_) if is_unverified => None,
            Some(email) => Some(email),
            None => self.preferred_username.as_ref(),
        };
        address.map(|address| address.trim().to_lowercase()).filter(|address| address.contains('@'))
    }

    fn check(&self, expected: &Expected<'_>) -> Result<(), TokenProblem> {
        let is_for_this_client = match &self.azp {
            Some(party) => party == expected.client_id,
            None => !self.aud.has_others(),
        };
        let nonce = self.nonce.as_deref().unwrap_or_default();
        let now = expected.now as f64;
        let checks = [
            (self.iss == expected.issuer, "names another issuer"),
            (self.aud.includes(expected.client_id) && is_for_this_client, "is for another client"),
            (verify_slices_are_equal(nonce.as_bytes(), expected.nonce.as_bytes()).is_ok(), "is of another sign-in"),
            (self.exp + CLOCK_DIFFERENCE_SECONDS > now, "has expired"),
            (self.iat - CLOCK_DIFFERENCE_SECONDS < now, "is from the future: check the clocks"),
            (!self.sub.is_empty() && self.sub.chars().count() <= LONGEST_SUBJECT, "names nobody"),
        ];
        match checks.into_iter().find(|(is_fine, _)| !is_fine) {
            Some((_, problem)) => Err(TokenProblem::Invalid(problem)),
            None => Ok(()),
        }
    }
}

impl ProviderKey {
    fn of_published(published: PublishedKey) -> Option<Self> {
        if published.purpose.is_some_and(|purpose| purpose != "sig") {
            return None;
        }

        let number = |text: Option<String>| URL_SAFE_NO_PAD.decode(text?.trim_end_matches('=')).ok();
        let (x, y) = (number(published.x), number(published.y));
        let key = match (published.kty.as_str(), published.crv.as_deref()) {
            ("RSA", _) => PublicKey::Rsa {
                modulus: without_leading_zeros(number(published.n)?),
                exponent: without_leading_zeros(number(published.e)?),
            },
            ("EC", Some("P-256")) => PublicKey::P256(point(&x?, &y?, 32)?),
            ("EC", Some("P-384")) => PublicKey::P384(point(&x?, &y?, 48)?),
            ("OKP", Some("Ed25519")) => PublicKey::Ed25519(x?),
            _ => return None,
        };
        Some(Self { id: published.kid, algorithm: published.alg, key })
    }

    fn may_have_signed(&self, header: &Header) -> bool {
        let has_id = header.kid.is_none() || header.kid == self.id;
        let is_for_algorithm = self.algorithm.as_ref().is_none_or(|algorithm| *algorithm == header.alg);
        has_id && is_for_algorithm && self.key.fits(&header.alg)
    }

    fn has_signed(&self, algorithm: &str, message: &[u8], signature: &[u8]) -> bool {
        let is_signed_with = |algorithm: &'static dyn VerificationAlgorithm, key: &[u8]| {
            UnparsedPublicKey::new(algorithm, key).verify(message, signature).is_ok()
        };
        match &self.key {
            PublicKey::Rsa { modulus, exponent } => rsa_parameters(algorithm).is_some_and(|parameters| {
                let key = RsaPublicKeyComponents { n: modulus.as_slice(), e: exponent.as_slice() };
                key.verify(parameters, message, signature).is_ok()
            }),
            PublicKey::P256(point) => is_signed_with(&ECDSA_P256_SHA256_FIXED, point),
            PublicKey::P384(point) => is_signed_with(&ECDSA_P384_SHA384_FIXED, point),
            PublicKey::Ed25519(key) => is_signed_with(&ED25519, key),
        }
    }
}

impl PublicKey {
    fn fits(&self, algorithm: &str) -> bool {
        match self {
            Self::Rsa { .. } => rsa_parameters(algorithm).is_some(),
            Self::P256(_) => algorithm == "ES256",
            Self::P384(_) => algorithm == "ES384",
            Self::Ed25519(_) => algorithm == "EdDSA",
        }
    }
}

fn rsa_parameters(algorithm: &str) -> Option<&'static RsaParameters> {
    match algorithm {
        "RS256" => Some(&RSA_PKCS1_2048_8192_SHA256),
        "RS384" => Some(&RSA_PKCS1_2048_8192_SHA384),
        "RS512" => Some(&RSA_PKCS1_2048_8192_SHA512),
        "PS256" => Some(&RSA_PSS_2048_8192_SHA256),
        "PS384" => Some(&RSA_PSS_2048_8192_SHA384),
        "PS512" => Some(&RSA_PSS_2048_8192_SHA512),
        _ => None,
    }
}

fn decoded<T: DeserializeOwned>(part: &str) -> Option<T> {
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).ok()?).ok()
}

fn without_leading_zeros(number: Vec<u8>) -> Vec<u8> {
    number.into_iter().skip_while(|byte| *byte == 0).collect()
}

fn point(x: &[u8], y: &[u8], coordinate_bytes: usize) -> Option<Vec<u8>> {
    let has_right_size = x.len() == coordinate_bytes && y.len() == coordinate_bytes;
    has_right_size.then(|| [&[UNCOMPRESSED_POINT][..], x, y].concat())
}
