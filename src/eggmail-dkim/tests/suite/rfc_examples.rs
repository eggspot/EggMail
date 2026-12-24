use std::sync::Arc;

use eggmail_dkim::{DkimFailure, DkimStatus, VerifierOptions, authentication_results};
use eggmail_testkit::StaticDns;

use crate::messages::{replaced, verifier_with, verify_one};

pub(crate) const RSA_1024_PRIVATE_KEY: &str = "\
    MIICXQIBAAKBgQDkHlOQoBTzWRiGs5V6NpP3idY6Wk08a5qhdR6wy5bdOKb2jLQi\
    Y/J16JYi0Qvx/byYzCNb3W91y3FutACDfzwQ/BC/e/8uBsCR+yz1Lxj+PL6lHvqM\
    KrM3rG4hstT5QjvHO9PzoxZyVYLzBfO2EeC3Ip3G+2kryOTIKT+l/K4w3QIDAQAB\
    AoGAH0cxOhFZDgzXWhDhnAJDw5s4roOXN4OhjiXa8W7Y3rhX3FJqmJSPuC8N9vQm\
    6SVbaLAE4SG5mLMueHlh4KXffEpuLEiNp9Ss3O4YfLiQpbRqE7Tm5SxKjvvQoZZe\
    zHorimOaChRL2it47iuWxzxSiRMv4c+j70GiWdxXnxe4UoECQQDzJB/0U58W7RZy\
    6enGVj2kWF732CoWFZWzi1FicudrBFoy63QwcowpoCazKtvZGMNlPWnC7x/6o8Gc\
    uSe0ga2xAkEA8C7PipPm1/1fTRQvj1o/dDmZp243044ZNyxjg+/OPN0oWCbXIGxy\
    WvmZbXriOWoSALJTjExEgraHEgnXssuk7QJBALl5ICsYMu6hMxO73gnfNayNgPxd\
    WFV6Z7ULnKyV7HSVYF0hgYOHjeYe9gaMtiJYoo0zGN+L3AAtNP9huqkWlzECQE1a\
    licIeVlo1e+qJ6Mgqr0Q7Aa7falZ448ccbSFYEPD6oFxiOl9Y9se9iYHZKKfIcst\
    o7DUw1/hz2Ck4N5JrgUCQQCyKveNvjzkkd8HjYs0SwM0fPjK16//5qDZ2UiDGnOe\
    uEzxBDAr518Z8VFbR41in3W4Y3yCDgQlLlcETrS+zYcL";
const RSA_1024_RECORD: &str = "v=DKIM1; k=rsa; p=\
    MIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQDkHlOQoBTzWR\
    iGs5V6NpP3idY6Wk08a5qhdR6wy5bdOKb2jLQiY/J16JYi0Qvx/byYzCNb3W91y3FutAC\
    DfzwQ/BC/e/8uBsCR+yz1Lxj+PL6lHvqMKrM3rG4hstT5QjvHO9PzoxZyVYLzBfO2EeC3\
    Ip3G+2kryOTIKT+l/K4w3QIDAQAB";
const RFC_8463_MESSAGE: &str = "DKIM-Signature: v=1; a=ed25519-sha256; c=relaxed/relaxed;\r\n \
    d=football.example.com; i=@football.example.com;\r\n \
    q=dns/txt; s=brisbane; t=1528637909; h=from : to :\r\n \
    subject : date : message-id : from : subject : date;\r\n \
    bh=2jUSOH9NhtVGCQWNr9BrIAPreKQjO6Sn7XIkfJVOzv8=;\r\n \
    b=/gCrinpcQOoIfuHNQIbq4pgh9kyIK3AQUdt9OdqQehSwhEIug4D11Bus\r\n \
    Fa3bT3FY5OsU7ZbnKELq+eXdp1Q1Dw==\r\n\
    DKIM-Signature: v=1; a=rsa-sha256; c=relaxed/relaxed;\r\n \
    d=football.example.com; i=@football.example.com;\r\n \
    q=dns/txt; s=test; t=1528637909; h=from : to : subject :\r\n \
    date : message-id : from : subject : date;\r\n \
    bh=2jUSOH9NhtVGCQWNr9BrIAPreKQjO6Sn7XIkfJVOzv8=;\r\n \
    b=F45dVWDfMbQDGHJFlXUNB2HKfbCeLRyhDXgFpEL8GwpsRe0IeIixNTe3\r\n \
    DhCVlUrSjV4BwcVcOF6+FF3Zo9Rpo1tFOeS9mPYQTnGdaSGsgeefOsk2Jz\r\n \
    dA+L10TeYt9BgDfQNZtKdN1WO//KgIqXP7OdEFE4LjFYNcUxZQ4FADY+8=\r\n\
    From: Joe SixPack <joe@football.example.com>\r\n\
    To: Suzie Q <suzie@shopping.example.net>\r\n\
    Subject: Is dinner ready?\r\n\
    Date: Fri, 11 Jul 2003 21:00:37 -0700 (PDT)\r\n\
    Message-ID: <20030712040037.46341.5F8J@football.example.com>\r\n\
    \r\n\
    Hi.\r\n\
    \r\n\
    We lost the game.  Are you hungry yet?\r\n\
    \r\n\
    Joe.\r\n";

fn rfc_8463_dns(extra_tags: &str) -> Arc<StaticDns> {
    let dns = StaticDns::default();
    dns.txt("test._domainkey.football.example.com", &format!("{RSA_1024_RECORD}{extra_tags}"));
    Arc::new(dns)
}

#[tokio::test]
async fn the_rsa_signature_of_rfc_8463_verifies_and_its_1024_bit_key_is_weak() {
    let results = verifier_with(rfc_8463_dns(""), VerifierOptions::default()).verify(RFC_8463_MESSAGE.as_bytes()).await;

    assert_eq!(results.len(), 2);
    assert_eq!(results[0].status, DkimStatus::PermError);
    assert_eq!(results[0].failure, Some(DkimFailure::KeyNotFound));
    assert!(results[1].is_pass(), "{}", results[1].reason);
    assert_eq!(results[1].key_bits, Some(1024));
    assert!(results[1].has_weak_key);
    assert_eq!(results[1].identity.as_deref(), Some("@football.example.com"));
}

#[tokio::test]
async fn both_signatures_of_rfc_8463_verify() {
    let dns = rfc_8463_dns("");
    let record = "v=DKIM1; k=ed25519; p=11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=";
    dns.txt("brisbane._domainkey.football.example.com", record);

    let verifier = verifier_with(dns, VerifierOptions::default());
    let results = verifier.verify(RFC_8463_MESSAGE.as_bytes()).await;
    let changed = verifier.verify(RFC_8463_MESSAGE.replace("Joe SixPack", "Joe Six").as_bytes()).await;

    assert!(results.iter().all(|result| result.is_pass()), "{}", results[0].reason);
    assert_eq!(results[0].algorithm.as_deref(), Some("ed25519-sha256"));
    assert!(changed.iter().all(|result| result.failure == Some(DkimFailure::SignatureMismatch)));
}

#[tokio::test]
async fn a_changed_rfc_8463_message_fails() {
    let changed = RFC_8463_MESSAGE.replace("Is dinner ready?", "Is lunch ready?");
    let results = verifier_with(rfc_8463_dns(""), VerifierOptions::default()).verify(changed.as_bytes()).await;

    assert_eq!(results[1].failure, Some(DkimFailure::SignatureMismatch));
}

#[tokio::test]
async fn weak_and_testing_keys_are_noted_in_the_authentication_results() {
    let results =
        verifier_with(rfc_8463_dns("; t=y"), VerifierOptions::default()).verify(RFC_8463_MESSAGE.as_bytes()).await;

    assert_eq!(
        authentication_results::format(&results[1]),
        "dkim=pass (1024-bit key; weak key; testing mode) header.d=football.example.com \
         header.i=@football.example.com header.s=test header.b=F45dVWDf"
    );
}

#[tokio::test]
async fn the_smallest_accepted_key_is_configurable() {
    let options = VerifierOptions { min_key_bits: 2048, ..VerifierOptions::default() };
    let results = verifier_with(rfc_8463_dns(""), options).verify(RFC_8463_MESSAGE.as_bytes()).await;

    assert_eq!(results[1].status, DkimStatus::Fail);
    assert_eq!(results[1].failure, Some(DkimFailure::KeyTooSmall));
    assert_eq!(results[1].key_bits, Some(1024));
}

#[tokio::test]
async fn the_body_hash_of_the_rfc_6376_example_is_accepted() {
    let message = "DKIM-Signature: v=1; a=rsa-sha256; s=brisbane; d=example.com;\r\n     \
        c=simple/simple; q=dns/txt; i=joe@football.example.com;\r\n     \
        h=Received : From : To : Subject : Date : Message-ID;\r\n     \
        bh=2jUSOH9NhtVGCQWNr9BrIAPreKQjO6Sn7XIkfJVOzv8=;\r\n     \
        b=AuUoFEfDxTDkHlLXSZEpZj79LICEps6eda7W3deTVFOk4yAUoqOB\r\n     \
        4nujc7YopdG5dWLSdNg6xNAZpOPr+kHxt1IrE+NahM6L/LbvaHut\r\n     \
        KVdkLLkpVaVVQPzeRDI009SO2Il5Lu7rDNH6mZckBdrIx0orEtZV\r\n     \
        4bmp/YzhwvcubU4=;\r\n\
        Received: from client1.football.example.com  [192.0.2.1]\r\n     \
        by submitserver.example.com with SUBMISSION;\r\n     \
        Fri, 11 Jul 2003 21:01:54 -0700 (PDT)\r\n\
        From: Joe SixPack <joe@football.example.com>\r\n\
        To: Suzie Q <suzie@shopping.example.net>\r\n\
        Subject: Is dinner ready?\r\n\
        Date: Fri, 11 Jul 2003 21:00:37 -0700 (PDT)\r\n\
        Message-ID: <20030712040037.46341.5F8J@football.example.com>\r\n\
        \r\n\
        Hi.\r\n\r\nWe lost the game. Are you hungry yet?\r\n\r\nJoe.\r\n";
    let record = "v=DKIM1; p=\
        MIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQDwIRP/UC3SBsEmGqZ9ZJW3/DkMoGeLnQg1fWn7/zYt\
        IxN2SnFCjxOCKG9v3b4jYfcTNh5ijSsq631uBItLa7od+v/RtdC2UzJ1lWT947qR+Rcac2gbto/NMqJ0\
        fzfVjH4OuKhitdY9tf6mcwGjaNBcWToIMmPSPDdQPNUYckcQ2QIDAQAB";
    let dns = StaticDns::default();
    dns.txt("brisbane._domainkey.example.com", record);
    let verifier = verifier_with(Arc::new(dns), VerifierOptions::default());

    let result = verify_one(&verifier, message).await;
    let other_body = verify_one(&verifier, replaced(message, "hungry", "thirsty")).await;

    assert_ne!(result.failure, Some(DkimFailure::BodyHashMismatch));
    assert_eq!(result.selector.as_deref(), Some("brisbane"));
    assert_eq!(result.identity.as_deref(), Some("joe@football.example.com"));
    assert_eq!(other_body.failure, Some(DkimFailure::BodyHashMismatch));
}
