use eggmail_webauthn::{Assertion, KnownKey, PasskeyProblem, Registered, Site};

use crate::authenticator::{
    Authenticator, CHALLENGE, CREDENTIAL, PRESENT_AND_VERIFIED, authenticator_data, client_data,
};

const SITE: Site<'static> = Site { id: "mail.example.com", origin: "https://mail.example.com" };

fn sign_in_with(
    authenticator: &Authenticator,
    data: &[u8],
    client_data: &[u8],
    sign_count: u32,
) -> Result<u32, PasskeyProblem> {
    let signature = authenticator.sign(data, client_data);
    let assertion = Assertion { client_data, authenticator_data: data, signature: &signature };
    SITE.check_sign_in(CHALLENGE, assertion, KnownKey { public_key: &authenticator.public_key(), sign_count })
}

#[test]
fn a_passkey_is_registered_and_signs_in() {
    for authenticator in [Authenticator::p256(), Authenticator::ed25519()] {
        let asked = client_data("webauthn.create", CHALLENGE, SITE.origin);
        let attestation = authenticator.attestation(SITE.id, PRESENT_AND_VERIFIED);

        let registered = SITE.check_registration(CHALLENGE, &asked, &attestation).unwrap();

        let expected =
            Registered { credential: CREDENTIAL.to_vec(), public_key: authenticator.public_key(), sign_count: 0 };
        assert_eq!(registered, expected);
        let data = authenticator_data(SITE.id, PRESENT_AND_VERIFIED, 7);
        assert_eq!(sign_in_with(&authenticator, &data, &client_data("webauthn.get", CHALLENGE, SITE.origin), 6), Ok(7));
    }
}

#[test]
fn an_answer_for_another_question_site_or_purpose_is_refused() {
    let authenticator = Authenticator::p256();
    let data = authenticator_data(SITE.id, PRESENT_AND_VERIFIED, 1);
    let cases = [
        (client_data("webauthn.get", b"another question", SITE.origin), PasskeyProblem::OtherChallenge),
        (client_data("webauthn.get", CHALLENGE, "https://mail.example.org"), PasskeyProblem::OtherSite),
        (client_data("webauthn.create", CHALLENGE, SITE.origin), PasskeyProblem::OtherPurpose),
        (b"no json".to_vec(), PasskeyProblem::Unreadable),
    ];
    for (asked, problem) in cases {
        assert_eq!(sign_in_with(&authenticator, &data, &asked, 0), Err(problem));
    }
}

#[test]
fn the_device_must_have_checked_who_uses_it() {
    let authenticator = Authenticator::p256();
    let asked = client_data("webauthn.get", CHALLENGE, SITE.origin);
    let cases = [
        (authenticator_data(SITE.id, 0x01, 1), PasskeyProblem::NotVerified),
        (authenticator_data(SITE.id, 0x04, 1), PasskeyProblem::NobodyPresent),
        (authenticator_data("other.example", PRESENT_AND_VERIFIED, 1), PasskeyProblem::OtherSite),
        (vec![0; 20], PasskeyProblem::Unreadable),
    ];
    for (data, problem) in cases {
        assert_eq!(sign_in_with(&authenticator, &data, &asked, 0), Err(problem));
    }
}

#[test]
fn a_copied_passkey_is_noticed_by_its_counter() {
    let authenticator = Authenticator::p256();
    let asked = client_data("webauthn.get", CHALLENGE, SITE.origin);
    let counted = |sign_count| authenticator_data(SITE.id, PRESENT_AND_VERIFIED, sign_count);

    assert_eq!(sign_in_with(&authenticator, &counted(5), &asked, 5), Err(PasskeyProblem::CopiedKey));
    assert_eq!(sign_in_with(&authenticator, &counted(0), &asked, 5), Err(PasskeyProblem::CopiedKey));
    assert_eq!(sign_in_with(&authenticator, &counted(0), &asked, 0), Ok(0));
}

#[test]
fn a_signature_of_another_key_is_refused() {
    let (own, other) = (Authenticator::p256(), Authenticator::p256());
    let asked = client_data("webauthn.get", CHALLENGE, SITE.origin);
    let data = authenticator_data(SITE.id, PRESENT_AND_VERIFIED, 1);
    let signature = other.sign(&data, &asked);
    let assertion = Assertion { client_data: &asked, authenticator_data: &data, signature: &signature };
    let key = own.public_key();

    let result = SITE.check_sign_in(CHALLENGE, assertion, KnownKey { public_key: &key, sign_count: 0 });

    assert_eq!(result, Err(PasskeyProblem::WrongSignature));
}
