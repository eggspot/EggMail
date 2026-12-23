use super::{Exit, WantedConnection, gateway_at};

fn taken(text: &str) -> (Option<WantedConnection>, String) {
    let mut arguments: Vec<_> = text.split_whitespace().map(str::to_owned).collect();
    let wanted = WantedConnection::take_from(&mut arguments).ok();
    (wanted, arguments.join(" "))
}

#[test]
fn the_address_of_a_gateway_is_brought_into_one_form() {
    let cases = [
        ("https://mail.example.com", Some("https://mail.example.com")),
        ("  https://Mail.Example.com/mail/?a=b ", Some("https://mail.example.com")),
        ("mail.example.com", Some("https://mail.example.com")),
        ("https://mail.example.com:8443/", Some("https://mail.example.com:8443")),
        ("http://localhost:8080", Some("http://localhost:8080")),
        ("http://127.0.0.1:8080", Some("http://127.0.0.1:8080")),
        ("http://mail.example.com", None),
        ("ftp://mail.example.com", None),
        ("https://", None),
        ("", None),
    ];
    for (text, expected) in cases {
        let gateway = gateway_at(text);
        assert_eq!(gateway.as_ref().ok().map(String::as_str), expected, "{text}");
        assert!(gateway.err().is_none_or(|refusal| refusal.exit == Exit::Usage), "{text}");
    }
}

#[test]
fn the_options_of_the_command_are_told_from_the_settings() {
    let (wanted, settings) = taken(
        "https://mail.example.com --name Attic --tenant home --agent-key-file agent.key --Sqlite:DataDirectory /data",
    );
    let wanted = wanted.expect("the command is complete");
    assert_eq!((wanted.server.as_str(), wanted.name.as_str()), ("https://mail.example.com", "Attic"));
    assert_eq!(wanted.tenant_slug.as_deref(), Some("home"));
    assert_eq!(wanted.agent_key_file.as_deref(), Some("agent.key".as_ref()));
    assert_eq!(settings, "--Sqlite:DataDirectory /data");
}

#[test]
fn a_server_without_a_name_is_called_by_its_computer() {
    let (wanted, _) = taken("mail.example.com");
    assert!(!wanted.expect("an address is enough").name.is_empty());
    let long_name = "n".repeat(300);
    let (wanted, _) = taken(&format!("mail.example.com --name {long_name}"));
    assert_eq!(wanted.expect("an address is enough").name.len(), 100);
}

#[test]
fn exactly_one_address_is_needed() {
    for text in ["", "--name Attic", "one.example.com two.example.com"] {
        assert_eq!(taken(text).0, None, "{text}");
    }
}
