use uuid::Uuid;

use super::{LocalPage, SignInAttempt};

fn attempt_for(page: &str) -> SignInAttempt {
    SignInAttempt::new(LocalPage::parse(page).expect("a page of this server"), false, None)
}

#[test]
fn an_attempt_survives_its_cookie() {
    let company = Uuid::from_u128(42);
    for (wants_to_stay, company) in [(false, None), (true, None), (false, Some(company)), (true, Some(company))] {
        let page = LocalPage::parse("/mail/thư đến?q=a b#top").expect("a page of this server");
        let attempt = SignInAttempt::new(page, wants_to_stay, company);
        let cookie = attempt.to_cookie();
        assert!(cookie.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte)), "{cookie}");
        assert_eq!((attempt.wants_to_stay(), attempt.company()), (wants_to_stay, company));
        assert_eq!(SignInAttempt::of_cookie(&cookie), Some(attempt));
    }
}

#[test]
fn a_damaged_cookie_is_no_attempt() {
    let cookie = attempt_for("/mail/").to_cookie();
    let to_elsewhere = cookie.split('.').next().unwrap_or_default().to_owned() + ".Ly9ldmlsLmV4YW1wbGU";
    for damaged in [
        "",
        ".",
        "x.Lw",
        &cookie[1..],
        &format!("{cookie}!"),
        &format!("{cookie}.x"),
        &format!("{cookie}.c-x"),
        &to_elsewhere,
    ] {
        assert_eq!(SignInAttempt::of_cookie(damaged), None, "{damaged}");
    }
}

#[test]
fn state_nonce_and_verifier_differ_and_tell_nothing_about_each_other() {
    let attempt = attempt_for("/");
    let values = [attempt.state(), attempt.nonce(), attempt.code_verifier()];
    for (index, value) in values.iter().enumerate() {
        assert_eq!(value.len(), 43);
        assert!(!values[index + 1..].contains(value) && !attempt.to_cookie().contains(value.as_str()));
    }

    assert!(attempt.is_state(&attempt.state()));
    assert!(!attempt.is_state(&attempt.nonce()) && !attempt.is_state(""));
    assert_ne!(attempt.state(), attempt_for("/").state());
}

#[test]
fn a_reason_is_added_to_the_query_of_a_page() {
    for (page, expected) in
        [("/", "/?why=a+b"), ("/mail/?q=1", "/mail/?q=1&why=a+b"), ("/mail/#inbox", "/mail/?why=a+b#inbox")]
    {
        let page = LocalPage::parse(page).expect("a page of this server");
        assert_eq!(page.with_query("why", "a b"), expected);
    }
}
