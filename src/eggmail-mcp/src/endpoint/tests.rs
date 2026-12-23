use super::with_explicit_port;

#[test]
fn an_origin_names_its_port() {
    for (origin, expected) in [
        ("https://mail.example.com", "https://mail.example.com:443"),
        ("http://mail.example.com", "http://mail.example.com:80"),
        ("http://localhost:8080", "http://localhost:8080"),
        ("https://[2001:db8::1]", "https://[2001:db8::1]:443"),
        ("https://[2001:db8::1]:8443", "https://[2001:db8::1]:8443"),
    ] {
        assert_eq!(with_explicit_port(origin.to_owned()), expected);
    }
}
