use eggmail_smtp_client::TlsStart;
use eggmail_storage::records::RelayRoute;
use eggmail_tls::{TlsUse, Validation};
use uuid::Uuid;

use super::relay_tls;

fn relay(tls_mode: &str) -> RelayRoute {
    RelayRoute {
        id: Uuid::nil(),
        name: "r".to_owned(),
        host: "relay.example".to_owned(),
        port: 587,
        tls_mode: tls_mode.to_owned(),
        user_name: None,
        password_protected: None,
        priority: 10,
        enabled: true,
        domains: vec!["*".to_owned()],
        sending_domains: Vec::new(),
    }
}

#[test]
fn each_tls_mode_of_a_relay_has_its_own_requirements() {
    use TlsStart::{AfterGreeting, Immediately};
    use TlsUse::{Disabled, Opportunistic, Required};
    let verified = Validation::Pkix { is_enforced: true };
    let cases = [
        ("none", Disabled, AfterGreeting, Validation::Unchecked),
        ("starttls", Opportunistic, AfterGreeting, Validation::Unchecked),
        ("required", Required, AfterGreeting, Validation::Unchecked),
        ("VERIFY", Required, AfterGreeting, verified.clone()),
        ("implicit", Required, Immediately, verified),
        ("unknown", Opportunistic, AfterGreeting, Validation::Unchecked),
    ];
    for (mode, tls, start, validation) in cases {
        let (requirements, actual_start) = relay_tls(&relay(mode));
        assert_eq!((tls, start), (requirements.tls, actual_start), "{mode}");
        assert_eq!(validation, requirements.validation, "{mode}");
        assert_eq!("relay.example", requirements.server_name, "{mode}");
    }
}
