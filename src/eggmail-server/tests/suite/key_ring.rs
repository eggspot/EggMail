use std::path::Path;

use aws_lc_rs::rand;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::hex;
use eggmail_core::secrets::{SecretError, SecretProtector as _, SecretPurpose};
use eggmail_server::error::Result;
use eggmail_server::secrets::key_ring::{SecretKeyRing, is_protected_at_rest, warning};
use eggmail_server::secrets::key_wrapping::{self, KeyWrapper, LocalKey};
use eggmail_server::secrets::rewrap::RewrapPlan;
use eggmail_server::settings::secrets::{KeyProtection, SecretsSettings};
use eggmail_storage::records::EncryptionKey;
use eggmail_testkit::CertificateRequest;
use p12_keystore::{Certificate, KeyStore, KeyStoreEntry, PrivateKey, PrivateKeyChain};

use crate::settings_rig::{problems, valid};
use crate::stores::{TestStore, only, together};

const DKIM: SecretPurpose = SecretPurpose::DkimKey;
const PASSWORD: &str = "pw";

fn new_key() -> [u8; 32] {
    let mut key = [0; 32];
    rand::fill(&mut key).expect("random bytes");
    key
}

fn text_of(path: &Path) -> &str {
    path.to_str().expect("the path is text")
}

fn local_key(key: &[u8]) -> KeyWrapper {
    KeyWrapper::LocalKey(LocalKey::new(key).expect("a key of 32 bytes"))
}

fn certificate_settings(store: &TestStore) -> SecretsSettings {
    let issued = CertificateRequest::for_hosts(&["eggmail-keys"]).with_rsa_key().self_signed();
    let key = PrivateKey::from_der(&issued.key).expect("the private key is read");
    let certificate = Certificate::from_der(&issued.encoded).expect("the certificate is read");
    let mut archive = KeyStore::new();
    let chain = PrivateKeyChain::new("keys", key, [certificate]);
    archive.add_entry("keys", KeyStoreEntry::PrivateKeyChain(chain));
    let archive = archive.writer(PASSWORD).write().expect("the archive is written");
    let path = store.write_file("keys.pfx", archive);
    let password = store.write_file("password.txt", format!("{PASSWORD}\n"));
    let settings = valid(&[
        ("Secrets:KeyProtection", "Certificate"),
        ("Secrets:CertificatePath", text_of(&path)),
        ("Secrets:CertificatePasswordFile", text_of(&password)),
    ]);
    settings.secrets
}

fn wrapper_of(settings: &SecretsSettings) -> KeyWrapper {
    KeyWrapper::of_settings(settings).unwrap_or_else(|problem| panic!("{problem}"))
}

async fn open(store: &TestStore, wrapper: &KeyWrapper) -> Result<SecretKeyRing> {
    SecretKeyRing::open(&store.config, wrapper, &*store.clock).await
}

async fn ring(store: &TestStore, wrapper: &KeyWrapper) -> SecretKeyRing {
    open(store, wrapper).await.unwrap_or_else(|error| panic!("the key ring opens: {error}"))
}

async fn refusal(store: &TestStore, wrapper: &KeyWrapper) -> String {
    open(store, wrapper).await.err().expect("the key ring is refused").to_string()
}

async fn stored(store: &TestStore) -> Vec<EncryptionKey> {
    store.config.encryption_keys().await.expect("the keys are readable")
}

async fn apply(store: &TestStore, target: &KeyWrapper, previous: Option<&KeyWrapper>) -> Result<usize> {
    let plan = RewrapPlan::of(&stored(store).await, target, previous)?;
    plan.apply(&store.config).await?;
    Ok(plan.changes.len())
}

async fn survives_a_restart(store: TestStore, wrapper: KeyWrapper, label: &str) {
    assert!(is_protected_at_rest(wrapper.protection(), &stored(&store).await));
    let sealed = ring(&store, &wrapper).await.protect(b"private", DKIM).expect("the secret is sealed");
    let store = store.reopen().await;
    assert_eq!(ring(&store, &wrapper).await.unprotect(&sealed, DKIM), Ok(b"private".to_vec()));

    let keys = stored(&store).await;
    assert!(is_protected_at_rest(wrapper.protection(), &keys));
    assert_eq!(warning(wrapper.protection(), &keys), None);
    let key = only(keys);
    assert!(key.wrapped_by.starts_with(label), "{}", key.wrapped_by);
    assert!(key.wrapped_key.len() > 32);
}

async fn survives_clear_then_rewrapped(store: TestStore, target: KeyWrapper) {
    let sealed = ring(&store, &KeyWrapper::Unprotected).await.protect(b"old", DKIM).expect("the secret is sealed");
    assert_eq!(ring(&store, &target).await.unprotect(&sealed, DKIM), Ok(b"old".to_vec()));
    let clear = stored(&store).await;
    assert!(!is_protected_at_rest(target.protection(), &clear));
    assert!(!is_protected_at_rest(KeyProtection::None, &clear));
    assert_eq!(warning(KeyProtection::None, &clear), None);
    let advice = warning(target.protection(), &clear).expect("the clear key is pointed out");
    assert!(advice.contains("mta secrets rewrap"), "{advice}");

    assert_eq!(apply(&store, &target, None).await.expect("the keys are wrapped"), 1);
    assert_eq!(apply(&store, &target, None).await.expect("the keys are wrapped"), 0);
    assert_eq!(ring(&store, &target).await.unprotect(&sealed, DKIM), Ok(b"old".to_vec()));
    let wrapped = stored(&store).await;
    assert!(is_protected_at_rest(target.protection(), &wrapped));
    assert_eq!(warning(target.protection(), &wrapped), None);
}

on_both_stores! {
    async fn secrets_survive_a_restart_under_a_local_key(store) {
        survives_a_restart(store, local_key(&new_key()), "localkey:").await;
    }

    async fn secrets_survive_a_restart_under_a_certificate(store) {
        let wrapper = wrapper_of(&certificate_settings(&store));
        survives_a_restart(store, wrapper, "certificate:").await;
    }

    async fn secrets_survive_a_restart_without_protection(store) {
        let sealed = ring(&store, &KeyWrapper::Unprotected).await.protect(b"private", DKIM).expect("it is sealed");
        let store = store.reopen().await;
        let ring = ring(&store, &KeyWrapper::Unprotected).await;
        assert_eq!(ring.unprotect(&sealed, DKIM), Ok(b"private".to_vec()));
        assert_eq!((ring.active_id(), only(stored(&store).await).wrapped_by.as_str()), (Some(1), "none"));
    }

    async fn replicas_that_start_together_use_one_key(store) {
        let wrapper = local_key(&new_key());
        let rings = together((0..6).map(|_| ring(&store, &wrapper))).await;
        let sealed = rings[0].protect(b"x", DKIM).expect("the secret is sealed");
        assert!(rings.iter().all(|ring| ring.unprotect(&sealed, DKIM) == Ok(b"x".to_vec())));
        only(stored(&store).await);
    }

    async fn a_secret_opens_only_for_its_purpose_and_unchanged(store) {
        let ring = ring(&store, &KeyWrapper::Unprotected).await;
        let sealed = ring.protect(b"x", DKIM).expect("the secret is sealed");
        assert_ne!(ring.protect(b"x", DKIM).expect("the secret is sealed"), sealed);
        assert_eq!(ring.unprotect(&sealed, SecretPurpose::WebhookSecret), Err(SecretError::Damaged));
        for position in [sealed.len() - 1, sealed.len() / 2] {
            let mut altered = sealed.clone();
            altered[position] ^= 1;
            assert_eq!(ring.unprotect(&altered, DKIM), Err(SecretError::Damaged), "{position}");
        }

        let mut of_another_ring = sealed.clone();
        of_another_ring[8] = 9;
        assert_eq!(ring.unprotect(&of_another_ring, DKIM), Err(SecretError::UnknownKey));
        for length in [0, 1, 9, 21] {
            assert_eq!(ring.unprotect(&sealed[..length], DKIM), Err(SecretError::Damaged), "{length}");
        }
    }

    async fn another_key_is_refused_at_the_start_and_makes_no_second_key(store) {
        let original = LocalKey::new(&new_key()).expect("a key of 32 bytes");
        let original_id = original.id().to_owned();
        let original = KeyWrapper::LocalKey(original);
        let sealed = ring(&store, &original).await.protect(b"x", DKIM).expect("the secret is sealed");
        let message = refusal(&store, &local_key(&new_key())).await;
        for part in ["Configure the original key", original_id.as_str()] {
            assert!(message.contains(part), "{part} is not in {message}");
        }

        only(stored(&store).await);
        assert_eq!(ring(&store, &original).await.unprotect(&sealed, DKIM), Ok(b"x".to_vec()));
    }

    async fn a_key_altered_in_the_database_is_refused(store) {
        for wrapper in [local_key(&new_key()), wrapper_of(&certificate_settings(&store))] {
            let mut key = EncryptionKey {
                key_id: 1,
                wrapped_key: wrapper.wrap(&new_key()).expect("the key is wrapped"),
                wrapped_by: wrapper.label(),
                created_at: store.now(),
            };
            assert!(SecretKeyRing::of_stored(std::slice::from_ref(&key), &wrapper).is_ok());
            *key.wrapped_key.last_mut().expect("the key has bytes") ^= 1;
            let error = SecretKeyRing::of_stored(&[key], &wrapper).err().expect("the key is refused");
            assert!(error.to_string().contains("damaged or was altered"), "{error}");
        }
    }

    async fn a_ring_under_a_key_needs_that_protection(store) {
        ring(&store, &local_key(&new_key())).await;
        for wrapper in [KeyWrapper::Unprotected, wrapper_of(&certificate_settings(&store))] {
            let message = refusal(&store, &wrapper).await;
            assert!(message.contains("wrapped by an external key"), "{message}");
            assert!(message.contains("mta secrets rewrap"), "{message}");
        }
    }

    async fn a_ring_under_a_certificate_needs_that_certificate(store) {
        ring(&store, &wrapper_of(&certificate_settings(&store))).await;
        for wrapper in [KeyWrapper::Unprotected, local_key(&new_key())] {
            let message = refusal(&store, &wrapper).await;
            assert!(message.contains("encrypted with a certificate"), "{message}");
        }

        let message = refusal(&store, &wrapper_of(&certificate_settings(&store))).await;
        assert!(message.contains("Configure the original key"), "{message}");
    }

    async fn a_clear_ring_can_be_put_under_a_local_key(store) {
        survives_clear_then_rewrapped(store, local_key(&new_key())).await;
    }

    async fn a_clear_ring_can_be_put_under_a_certificate(store) {
        let target = wrapper_of(&certificate_settings(&store));
        survives_clear_then_rewrapped(store, target).await;
    }

    async fn a_ring_moves_to_a_new_key_when_the_old_one_is_given(store) {
        let (old, new) = (local_key(&new_key()), local_key(&new_key()));
        let sealed = ring(&store, &old).await.protect(b"x", DKIM).expect("the secret is sealed");
        let error = apply(&store, &new, None).await.expect_err("the old key is needed");
        assert!(error.to_string().contains("--from-kms-key-file"), "{error}");
        assert_eq!(apply(&store, &new, Some(&old)).await.expect("the keys are wrapped again"), 1);
        assert_eq!(ring(&store, &new).await.unprotect(&sealed, DKIM), Ok(b"x".to_vec()));
        assert!(refusal(&store, &old).await.contains("Configure the original key"));
    }

    async fn a_ring_under_a_certificate_cannot_be_moved_to_a_key(store) {
        ring(&store, &wrapper_of(&certificate_settings(&store))).await;
        let before = stored(&store).await;
        let error = apply(&store, &local_key(&new_key()), None).await.expect_err("it cannot be converted");
        assert!(error.to_string().contains("cannot be converted"), "{error}");
        assert_eq!(stored(&store).await, before);
    }
}

on_sqlite_store! {
    async fn one_key_may_be_given_as_a_file_or_a_value_in_any_form(store) {
        let key = new_key();
        let wrapper = local_key(&key);
        let wrapped = wrapper.wrap(b"hello").expect("the key is wrapped");
        let (base64, hex) = (STANDARD.encode(key), hex::encode(&key));
        let files = [
            store.write_file("raw.key", key),
            store.write_file("base64.key", format!("{base64}\n")),
            store.write_file("hex.key", format!("{hex}\r\n")),
        ];
        let mut given: Vec<_> = files.iter().map(|file| ("Secrets:KmsKeyFile", text_of(file))).collect();
        let upper_case = hex.to_uppercase();
        given.extend([&base64, &hex, &upper_case].map(|text| ("Secrets:KmsKey", text.as_str())));
        for setting in given {
            let settings = valid(&[("Secrets:KeyProtection", "Kms"), setting]).secrets;
            let read = wrapper_of(&settings);
            assert_eq!(read.label(), wrapper.label(), "{}", setting.0);
            let KeyWrapper::LocalKey(read) = read else {
                panic!("a local key is configured");
            };
            assert_eq!(read.unwrap(&wrapped).expect("the key opens").as_slice(), b"hello");
        }
    }

    async fn a_key_file_wins_over_a_value_and_both_ways_are_judged(store) {
        let file = store.write_file("ring.key", STANDARD.encode(new_key()));
        make_private(&file);
        let of_file = ("Secrets:KmsKeyFile", text_of(&file));
        let protection = ("Secrets:KeyProtection", "Kms");
        let value = STANDARD.encode(new_key());
        let both = valid(&[protection, of_file, ("Secrets:KmsKey", &value)]).secrets;
        assert_eq!(both.kms_key.as_ref(), Some(&value));
        let expected = LocalKey::read(Some(&file), None).expect("the file is read");
        assert_eq!(wrapper_of(&both).label(), format!("localkey:{}", expected.id()));

        assert!(key_wrapping::warnings(&valid(&[protection, of_file]).secrets).is_empty());
        assert!(key_wrapping::warnings(&valid(&[]).secrets).is_empty());
        let warnings = key_wrapping::warnings(&valid(&[protection, ("Secrets:KmsKey", &value)]).secrets);
        assert!(only(warnings).contains("process environment"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;

            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).expect("the mode is set");
            let warnings = key_wrapping::warnings(&valid(&[protection, of_file]).secrets);
            assert!(only(warnings).contains("readable by other users"));
        }
    }

    async fn no_message_and_no_stored_key_shows_a_wrapping_key(store) {
        let (key, other) = (new_key(), new_key());
        ring(&store, &local_key(&key)).await;
        let protection = ("Secrets:KeyProtection", "Kms");
        let value = STANDARD.encode(other);
        let unusable = format!("not-base64-at-all-{}", hex::encode(&other));
        let mut messages = vec![refusal(&store, &local_key(&other)).await];
        messages.extend(problems(&[protection, ("Secrets:KmsKey", &unusable)]));
        messages.extend(key_wrapping::warnings(&valid(&[protection, ("Secrets:KmsKey", &value)]).secrets));
        messages.push(format!("{:?} {:?}", stored(&store).await, store.log.entries()));
        assert_eq!(messages.len(), 4);
        for secret in [key, other] {
            let base64 = STANDARD.encode(secret);
            let shapes = [base64.trim_end_matches('=').to_owned(), hex::encode(&secret), format!("{secret:?}")];
            for message in &messages {
                let message = message.to_lowercase();
                assert!(!shapes.iter().any(|shape| message.contains(&shape.to_lowercase())), "{message}");
            }
        }
    }

    async fn a_certificate_file_that_cannot_be_used_is_explained(store) {
        let protection = ("Secrets:KeyProtection", "Certificate");
        let missing = store.directory().join("missing.pfx");
        let text = store.write_file("text.pfx", "not a certificate");
        let cases = [(vec![], "Secrets:CertificatePath is required"), (vec![text_of(&missing)], "cannot be read")];
        let cases = cases.into_iter().chain([(vec![text_of(&text)], "is not a PKCS#12 file")]);
        for (path, part) in cases {
            let mut settings = vec![protection];
            settings.extend(path.into_iter().map(|path| ("Secrets:CertificatePath", path)));
            let problem = only(problems(&settings));
            assert!(problem.contains(part), "{problem}");
        }

        let good = certificate_settings(&store);
        let path = good.certificate_path.as_deref().expect("a path is set");
        let without_password = problems(&[protection, ("Secrets:CertificatePath", text_of(path))]);
        assert!(only(without_password).contains("this password opens"));
    }
}

#[cfg(unix)]
fn make_private(file: &Path) {
    use std::os::unix::fs::PermissionsExt as _;

    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600)).expect("the mode is set");
}

#[cfg(not(unix))]
fn make_private(_file: &Path) {}

#[test]
fn a_local_key_authenticates_what_it_opens() {
    let bytes = new_key();
    let key = LocalKey::new(&bytes).expect("a key of 32 bytes");
    let mut wrapped = key.wrap(b"hello").expect("the key is wrapped");
    assert_ne!(key.wrap(b"hello").expect("the key is wrapped"), wrapped);
    let same = LocalKey::new(&bytes).expect("a key of 32 bytes");
    assert_eq!(same.id(), key.id());
    assert_eq!(same.unwrap(&wrapped).expect("the key opens").as_slice(), b"hello");

    *wrapped.last_mut().expect("the key has bytes") ^= 1;
    assert!(key.unwrap(&wrapped).is_none());
    assert!(key.unwrap(&[1, 2, 3]).is_none());
    assert!(LocalKey::new(&[0; 16]).is_none());
    assert_ne!(LocalKey::new(&new_key()).expect("a key of 32 bytes").id(), key.id());
}

#[test]
fn a_missing_or_unusable_key_stops_the_start_and_says_how_to_make_one() {
    let cases = [
        (None, "Secrets:KmsKeyFile"),
        (Some("dG9vc2hvcnQ="), "exactly 32 bytes"),
        (Some("not base64 at all!"), "exactly 32 bytes"),
    ];
    for (key, part) in cases {
        let mut settings = vec![("Secrets:KeyProtection", "Kms")];
        settings.extend(key.map(|key| ("Secrets:KmsKey", key)));
        let problem = only(problems(&settings));
        assert!(problem.contains(part) && problem.contains("openssl rand -base64 32"), "{problem}");
        assert!(key.is_none_or(|key| !problem.contains(key)), "{problem}");
    }

    let missing = ("Secrets:KmsKeyFile", "no-such-folder/missing.key");
    let problem = only(problems(&[("Secrets:KeyProtection", "Kms"), missing]));
    assert!(problem.contains("missing.key"), "{problem}");
}

#[test]
fn an_unknown_key_service_says_what_exists_and_what_to_do() {
    let service = ("Secrets:KmsProvider", "aws-kms");
    let problem = only(problems(&[("Secrets:KeyProtection", "Kms"), service]));
    for part in ["'aws-kms'", "LocalKey", "docs/open-questions.md", "Secrets:KeyProtection=Certificate"] {
        assert!(problem.contains(part), "{part} is not in {problem}");
    }

    assert!(problems(&[service]).is_empty());
}
