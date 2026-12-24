use eggmail_webauthn::{AuthenticatorData, Cbor, PublicKey};

const LONGEST_CREDENTIAL: usize = 1023;

pub(crate) fn run(input: &[u8]) {
    if let Some((value, rest)) = Cbor::parse(input) {
        assert!(rest.len() < input.len() && input.ends_with(rest), "the rest is not the end of the input");
        if let Some(data) = value.named("authData").and_then(Cbor::as_bytes) {
            check_authenticator_data(data);
        }
    }

    check_authenticator_data(input);
    check_key(input);
}

fn check_authenticator_data(data: &[u8]) {
    let Some(read) = AuthenticatorData::parse(data) else {
        return;
    };
    assert_eq!(read.rp_id_hash.len(), 32, "a site is named by a SHA-256 digest");
    if let Some(credential) = read.credential {
        assert!((1..=LONGEST_CREDENTIAL).contains(&credential.id.len()), "a credential has 1 to 1023 bytes");
        assert!(data.ends_with(credential.public_key), "the key is not the end of the data");
        check_key(credential.public_key);
    }
}

fn check_key(key: &[u8]) {
    if let Some(key) = PublicKey::parse(key) {
        assert!(!key.verifies(b"message", b""), "an empty signature is accepted");
    }
}
