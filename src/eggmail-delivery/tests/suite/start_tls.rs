use eggmail_storage::records::{MessageEvent, MessageEventType};
use eggmail_testkit::{CertificateRequest, FakeMailHost, HostBehaviour, StartTlsConduct};
use eggmail_tls::TlsLevel;

use crate::lab::{BROKEN_HANDSHAKES, Lab, LabOptions, Presented};
use crate::rig::{MX_HOST, RECIPIENT};

const ONE: &str = "one@dest.example";
const TWO: &str = "two@dest.example";

const PRESENTED: [Presented; 4] =
    [Presented::Valid, Presented::Expired, Presented::ForAnotherName, Presented::FromAnUnknownAuthority];

fn codes(event: &MessageEvent) -> (Option<u16>, Option<&str>) {
    (event.smtp_code, event.enhanced_code.as_deref())
}

fn were_encrypted(host: &FakeMailHost) -> Vec<bool> {
    host.messages().iter().map(|message| message.is_encrypted).collect()
}

#[tokio::test]
async fn mail_is_encrypted_when_it_can_be_even_with_a_certificate_nobody_vouches_for() {
    let (lab, host) = Lab::with_default_host().await;
    let certificate = CertificateRequest::for_hosts(&[MX_HOST]).self_signed();
    host.change(|behaviour| behaviour.certificates = Some(certificate.for_server()));
    let tls = lab.deliver_over_tls(RECIPIENT).await;
    assert!(host.only_message().is_encrypted);
    assert!(tls.used && !tls.verified && tls.start_tls_advertised && !tls.plaintext_fallback, "{tls:?}");
}

#[tokio::test]
async fn mail_to_a_host_that_never_offers_encryption_goes_out_in_plaintext_and_the_record_says_so() {
    let (lab, host) = Lab::with_default_host().await;
    let tls = lab.deliver_over_tls(RECIPIENT).await;
    assert!(!host.only_message().is_encrypted);
    assert!(!tls.used && !tls.start_tls_advertised && tls.plaintext_fallback, "{tls:?}");
}

#[tokio::test]
async fn certificates_only_matter_when_they_must_be_verified() {
    for level in [TlsLevel::May, TlsLevel::Encrypt] {
        for presented in PRESENTED {
            let (lab, host) = Lab::with_tls_host(LabOptions::at_level(level), presented).await;
            let tls = lab.deliver_over_tls(RECIPIENT).await;
            assert!(host.only_message().is_encrypted, "{level:?} {presented:?}");
            assert_eq!(tls.verified, presented == Presented::Valid, "{level:?} {presented:?}");
        }
    }

    let (lab, host) = Lab::with_tls_host(LabOptions::at_level(TlsLevel::Verify), Presented::Valid).await;
    assert!(lab.deliver_over_tls(RECIPIENT).await.verified);
    assert!(host.only_message().is_encrypted);
}

#[tokio::test]
async fn a_certificate_that_fails_verification_delays_the_mail_until_it_is_replaced() {
    for presented in PRESENTED.into_iter().filter(|presented| *presented != Presented::Valid) {
        let (lab, host) = Lab::with_tls_host(LabOptions::at_level(TlsLevel::Verify), presented).await;
        let (message_id, deferred) = lab.defer(RECIPIENT).await;
        assert_eq!(codes(&deferred), (Some(451), Some("4.7.5")), "{presented:?}");
        assert_eq!((host.messages().len(), host.connection_count()), (0, 1), "{presented:?}");

        lab.present(&host, Presented::Valid);
        let delivered = lab.retry_and_deliver(message_id).await;
        assert!(delivered.tls.expect("the details of the session").verified);
        assert!(host.only_message().is_encrypted);
    }
}

#[tokio::test]
async fn mail_that_must_be_encrypted_waits_until_the_host_offers_it() {
    for level in [TlsLevel::Encrypt, TlsLevel::Verify] {
        let (lab, host) = Lab::with_host(LabOptions::at_level(level), HostBehaviour::default()).await;
        let (message_id, deferred) = lab.defer(RECIPIENT).await;
        assert_eq!(codes(&deferred), (Some(451), Some("4.7.5")));
        assert!(host.messages().is_empty());

        lab.present(&host, Presented::Valid);
        lab.retry_and_deliver(message_id).await;
        assert!(host.only_message().is_encrypted);
    }
}

#[tokio::test]
async fn a_refused_upgrade_is_followed_by_plaintext_only_when_encryption_is_optional() {
    for level in [TlsLevel::May, TlsLevel::Encrypt, TlsLevel::Verify] {
        let (lab, host) = Lab::with_tls_host(LabOptions::at_level(level), Presented::Valid).await;
        host.change(|behaviour| behaviour.start_tls = StartTlsConduct::Refuses);
        if level == TlsLevel::May {
            let tls = lab.deliver_over_tls(RECIPIENT).await;
            assert!(!host.only_message().is_encrypted && tls.plaintext_fallback);
        } else {
            lab.defer(RECIPIENT).await;
            assert!(host.messages().is_empty(), "{level:?}");
        }
    }
}

#[tokio::test]
async fn a_host_that_stops_offering_encryption_is_followed_into_plaintext_only_when_encryption_is_optional() {
    for level in [TlsLevel::May, TlsLevel::Encrypt, TlsLevel::Verify] {
        let (lab, host) = Lab::with_tls_host(LabOptions::at_level(level), Presented::Valid).await;
        lab.deliver(ONE).await;
        host.change(|behaviour| behaviour.certificates = None);
        host.drop_connections();
        if level == TlsLevel::May {
            lab.deliver(TWO).await;
            assert_eq!(were_encrypted(&host), [true, false]);
        } else {
            let (_, deferred) = lab.defer(TWO).await;
            assert_eq!(codes(&deferred).1, Some("4.7.5"));
            assert_eq!(were_encrypted(&host), [true], "{level:?}");
        }
    }
}

#[tokio::test]
async fn a_broken_handshake_leads_to_a_second_connection_in_plaintext_when_encryption_is_optional() {
    for conduct in BROKEN_HANDSHAKES {
        let (lab, host) = Lab::with_tls_host(LabOptions::default(), Presented::Valid).await;
        host.change(|behaviour| behaviour.start_tls = conduct);
        let message_id = lab.rig.send_to(&[RECIPIENT]).await;
        let delivered = lab.rig.event(message_id, MessageEventType::Delivered).await;
        assert!(!lab.rig.has_event(message_id, MessageEventType::Deferred).await);
        assert!(!host.only_message().is_encrypted);
        assert_eq!(host.connection_count(), 2, "{conduct:?}");
        let tls = delivered.tls.expect("the details of the session");
        assert!(!tls.used && tls.start_tls_advertised && tls.plaintext_fallback, "{conduct:?} {tls:?}");
    }
}

#[tokio::test]
async fn a_broken_handshake_delays_mail_that_must_be_encrypted_and_injected_data_is_named_as_such() {
    for level in [TlsLevel::Encrypt, TlsLevel::Verify] {
        for conduct in BROKEN_HANDSHAKES {
            let (lab, host) = Lab::with_tls_host(LabOptions::at_level(level), Presented::Valid).await;
            host.change(|behaviour| behaviour.start_tls = conduct);
            let (_, deferred) = lab.defer(RECIPIENT).await;
            assert_eq!(codes(&deferred).1, Some("4.7.5"), "{level:?} {conduct:?}");
            assert_eq!((host.messages().len(), host.connection_count()), (0, 1), "{level:?} {conduct:?}");
            if conduct == StartTlsConduct::SendsDataBehindItsReply {
                assert!(deferred.message.expect("a reason").contains("injection"));
            }
        }
    }
}
