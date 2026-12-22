const CATEGORIES: [(&[&str], &str); 10] = [
    (&["ACME HTTP-01:"], "the port for the HTTP-01 challenge could not be bound"),
    (&["wildcard"], "a wildcard name needs DNS-01"),
    (&["external account"], "the CA needs or refused external account binding"),
    (&["Cloudflare: "], "the DNS provider (Cloudflare) could not publish or remove the challenge record"),
    (&["Authorization for"], "the CA could not validate the challenge"),
    (
        &["The CA issued a certificate", "The CA sent no certificate", "certificate chain"],
        "the CA sent a certificate that does not match the order",
    ),
    (&["could not be reached", "did not answer in time"], "the CA could not be reached"),
    (&["answer this client cannot read"], "the CA's answer could not be understood"),
    (&["The order is still", "The CA marked the order invalid"], "the CA did not finish the order"),
    (&["ACME server error", "ACME error"], "the CA refused the request"),
];
const UNKNOWN: &str = "the order failed";

pub fn describe(last_error: Option<&str>) -> &'static str {
    let text = last_error.unwrap_or_default().to_ascii_lowercase();
    let is_named = |signs: &[&str]| signs.iter().any(|sign| text.contains(&sign.to_ascii_lowercase()));
    CATEGORIES.iter().find(|(signs, _)| is_named(signs)).map_or(UNKNOWN, |(_, category)| category)
}
