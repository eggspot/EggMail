use std::io::{Cursor, Read as _, Write as _};
use std::sync::Arc;

use eggmail_testkit::{IssuedCertificate, ManualClock};
use eggmail_tls::{PeerReport, PeerVerifier, TlsFailure, TlsRequirements, TrustStore};
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName};
use rustls::sign::CertifiedKey;
use rustls::version::{TLS12, TLS13};
use rustls::{
    ClientConnection, Connection, ProtocolVersion, ServerConfig, ServerConnection, SupportedProtocolVersion,
};

use crate::peers::{checked_but_not_enforced, dane, trusting};
use crate::pki::{MX, NOW, Pki, self_signed, tlsa};

struct Handshake {
    result: Result<ProtocolVersion, rustls::Error>,
    report: PeerReport,
}

fn shake_hands(requirements: TlsRequirements, trust: TrustStore, chain: &[&IssuedCertificate]) -> Handshake {
    shake_hands_with_key(requirements, trust, chain, chain[0], &[&TLS13, &TLS12])
}

fn shake_hands_with_key(
    requirements: TlsRequirements,
    trust: TrustStore,
    chain: &[&IssuedCertificate],
    key: &IssuedCertificate,
    versions: &[&'static SupportedProtocolVersion],
) -> Handshake {
    let verifier = PeerVerifier::new(requirements, trust, Arc::new(ManualClock::starting_at(NOW)));
    let name = ServerName::try_from(MX).expect("a server name");
    let config = verifier.client_config().expect("a client configuration");
    let client = ClientConnection::new(Arc::new(config), name).expect("a client");
    let server = ServerConnection::new(server_config(chain, key, versions)).expect("a server");
    let result = run(client, server);
    Handshake { result, report: verifier.report().expect("a report") }
}

fn server_config(
    chain: &[&IssuedCertificate],
    key: &IssuedCertificate,
    versions: &[&'static SupportedProtocolVersion],
) -> Arc<ServerConfig> {
    let provider = aws_lc_rs::default_provider();
    let key = PrivatePkcs8KeyDer::from(key.key.clone()).into();
    let key = provider.key_provider.load_private_key(key).expect("a private key");
    let chain = chain.iter().map(|certificate| CertificateDer::from(certificate.encoded.clone())).collect();
    let resolver = rustls::sign::SingleCertAndKey::from(CertifiedKey::new(chain, key));
    let config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(versions)
        .expect("protocol versions")
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(resolver));
    Arc::new(config)
}

fn run(client: ClientConnection, server: ServerConnection) -> Result<ProtocolVersion, rustls::Error> {
    let (mut client, mut server) = (Connection::Client(client), Connection::Server(server));
    while client.is_handshaking() || server.is_handshaking() {
        pass_on(&mut client, &mut server)?;
        pass_on(&mut server, &mut client)?;
    }

    client.writer().write_all(b"hello").expect("room for a greeting");
    pass_on(&mut client, &mut server)?;
    let mut greeting = [0; 5];
    server.reader().read_exact(&mut greeting).expect("the greeting");
    assert_eq!(&greeting, b"hello");
    Ok(client.protocol_version().expect("a protocol version"))
}

fn pass_on(from: &mut Connection, to: &mut Connection) -> Result<(), rustls::Error> {
    let mut bytes = Vec::new();
    while from.wants_write() {
        from.write_tls(&mut bytes).expect("a write to memory");
    }

    let mut bytes = Cursor::new(bytes);
    while usize::try_from(bytes.position()).expect("a position") < bytes.get_ref().len() {
        to.read_tls(&mut bytes).expect("a read from memory");
        to.process_new_packets()?;
    }

    Ok(())
}

#[test]
fn a_verified_server_is_accepted_with_either_protocol_version() {
    let pki = Pki::shared();
    for (version, expected) in [(&TLS13, ProtocolVersion::TLSv1_3), (&TLS12, ProtocolVersion::TLSv1_2)] {
        let handshake = shake_hands_with_key(
            TlsRequirements::verified(MX),
            trusting(&[&pki.root]),
            &[&pki.leaf, &pki.intermediate],
            &pki.leaf,
            &[version],
        );

        assert_eq!(handshake.result, Ok(expected), "{:?}", handshake.report.notes);
        assert!(handshake.report.is_verified);
    }
}

#[test]
fn an_enforced_check_ends_the_handshake() {
    let pki = Pki::for_hosts(&["wrong.example.org"]);

    let handshake =
        shake_hands(TlsRequirements::verified(MX), trusting(&[&pki.root]), &[&pki.leaf, &pki.intermediate]);

    assert!(handshake.result.is_err());
    assert_eq!(handshake.report.failure, Some(TlsFailure::CertificateHostMismatch));
}

#[test]
fn a_check_that_is_not_enforced_lets_the_handshake_finish() {
    let pki = Pki::for_hosts(&["wrong.example.org"]);

    let handshake =
        shake_hands(checked_but_not_enforced(MX), trusting(&[&pki.root]), &[&pki.leaf, &pki.intermediate]);

    assert!(handshake.result.is_ok());
    assert!(!handshake.report.is_verified);
    assert_eq!(handshake.report.failure, Some(TlsFailure::CertificateHostMismatch));
}

#[test]
fn an_opportunistic_connection_accepts_a_self_signed_server() {
    let own = self_signed(&[MX]);

    let handshake = shake_hands(TlsRequirements::opportunistic(MX), trusting(&[]), &[&own]);

    assert!(handshake.result.is_ok());
    assert_eq!(handshake.report.problems.to_string(), "RemoteCertificateChainErrors");
}

#[test]
fn dane_accepts_the_published_server_and_no_other() {
    let own = self_signed(&["not-the-mx.example.net"]);
    let other = self_signed(&[MX]);

    let published = shake_hands(dane(vec![tlsa(&own, 3, 1, 1)], &[MX]), trusting(&[]), &[&own]);
    let unpublished = shake_hands(dane(vec![tlsa(&other, 3, 1, 1)], &[MX]), trusting(&[]), &[&own]);

    assert!(published.result.is_ok() && published.report.is_verified);
    assert!(unpublished.result.is_err());
    assert_eq!(unpublished.report.failure, Some(TlsFailure::ValidationFailure));
}

#[test]
fn dane_anchors_at_a_presented_intermediate_or_a_root_that_is_only_published() {
    let pki = Pki::shared();
    for record in [tlsa(&pki.intermediate, 2, 1, 1), tlsa(&pki.root, 2, 0, 0)] {
        let handshake = shake_hands(dane(vec![record], &[MX]), trusting(&[]), &[&pki.leaf, &pki.intermediate]);

        assert!(handshake.result.is_ok(), "{:?}", handshake.report.notes);
    }
}

#[test]
fn a_server_without_the_key_of_its_certificate_is_never_verified() {
    let pki = Pki::shared();
    let thief = self_signed(&[MX]);
    for version in [&TLS13, &TLS12] {
        let shake = |requirements| {
            let chain = [&pki.leaf, &pki.intermediate];
            shake_hands_with_key(requirements, trusting(&[&pki.root]), &chain, &thief, &[version])
        };

        assert!(shake(TlsRequirements::verified(MX)).result.is_err());
        assert!(shake(dane(vec![tlsa(&pki.leaf, 3, 1, 1)], &[MX])).result.is_err());
        for requirements in [TlsRequirements::opportunistic(MX), checked_but_not_enforced(MX)] {
            let tolerated = shake(requirements);

            assert!(tolerated.result.is_ok());
            assert!(!tolerated.report.is_verified);
        }
    }
}
