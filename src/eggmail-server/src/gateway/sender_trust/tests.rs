use eggmail_storage::records::{InboundAuthResults, InboundVerdict};

use super::vouches_for_sender;

const BOB: &str = "Bob@Mail.Sender.test";

fn auth(spf: Option<&str>, dkim: Option<&str>) -> InboundAuthResults {
    let verdict = |domain: Option<&str>| if domain.is_some() { InboundVerdict::Pass } else { InboundVerdict::Fail };
    InboundAuthResults {
        spf: verdict(spf),
        spf_domain: spf.map(str::to_owned),
        dkim: verdict(dkim),
        dkim_domain: dkim.map(str::to_owned),
        ..InboundAuthResults::NOT_CHECKED
    }
}

#[test]
fn only_the_domain_of_the_sender_can_vouch_for_it() {
    for (spf, dkim, expected) in [
        (None, None, false),
        (Some("mail.sender.test"), None, true),
        (Some("sender.test"), None, false),
        (None, Some("mail.sender.test"), true),
        (None, Some("sender.test"), true),
        (None, Some("r.test"), false),
        (None, Some("test"), false),
        (None, Some("deeper.mail.sender.test"), false),
        (Some("other.test"), Some("other.test"), false),
    ] {
        assert_eq!(vouches_for_sender(&auth(spf, dkim), BOB), expected, "{spf:?} {dkim:?}");
    }

    assert!(!vouches_for_sender(&auth(Some("mail.sender.test"), None), ""));
}
