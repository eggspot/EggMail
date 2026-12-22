use eggmail_server::tls::acme::failure_category::describe;

#[test]
fn a_failure_is_shown_as_one_of_a_few_categories() {
    for (error, expected) in [
        ("ACME HTTP-01: :: port 80 is already in use", "the port for the HTTP-01 challenge could not be bound"),
        ("ACME HTTP-01: not allowed to listen", "the port for the HTTP-01 challenge could not be bound"),
        ("'*.example.com' is a wildcard name, which only DNS-01 can prove", "a wildcard name needs DNS-01"),
        (
            "This CA requires external account binding: set Acme:EabKeyId",
            "the CA needs or refused external account binding",
        ),
        (
            "ACME server error: External account binding failed",
            "the CA needs or refused external account binding",
        ),
        (
            "Cloudflare: could not look up the zone (HTTP 403, 9109: Invalid access token).",
            "the DNS provider (Cloudflare) could not publish or remove the challenge record",
        ),
        ("Authorization for mx.example.com ended as Invalid", "the CA could not validate the challenge"),
        ("The order is still Processing after it was finalized", "the CA did not finish the order"),
        ("The CA marked the order invalid after it was finalized", "the CA did not finish the order"),
        ("The ACME server did not answer in time.", "the CA could not be reached"),
        ("ACME server error: rateLimited", "the CA refused the request"),
        ("ACME error: bad thing", "the CA refused the request"),
        ("dns timeout", "the order failed"),
    ] {
        assert_eq!(describe(Some(error)), expected, "{error}");
    }

    assert_eq!(describe(None), "the order failed");
}
