use eggmail_storage::records::{InboundAuthResults, InboundVerdict};

use super::{vouched_writers, vouches_for_sender};

const BOB: &str = "Bob@Mail.Sender.test";

fn auth(
    spf: Option<&str>,
    dkim: Option<&str>,
    dmarc: InboundVerdict,
) -> InboundAuthResults {
    let verdict = |domain: Option<&str>| if domain.is_some() { InboundVerdict::Pass } else { InboundVerdict::Fail };
    InboundAuthResults {
        spf: verdict(spf),
        spf_domain: spf.map(str::to_owned),
        dkim: verdict(dkim),
        dkim_domain: dkim.map(str::to_owned),
        dmarc,
        ..InboundAuthResults::NOT_CHECKED
    }
}

#[test]
fn only_the_domain_of_the_sender_can_vouch_for_it() {
    let none = InboundVerdict::None;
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
        assert_eq!(vouches_for_sender(&auth(spf, dkim, none), BOB), expected, "{spf:?} {dkim:?}");
    }

    assert!(!vouches_for_sender(&auth(Some("mail.sender.test"), None, none), ""));
}

#[test]
fn the_shown_writer_counts_only_when_its_domain_vouches_for_it() {
    let shown = Some("carol@shown.test");
    let (pass, fail) = (InboundVerdict::Pass, InboundVerdict::Fail);
    for (auth, expected) in [
        (auth(None, None, fail), vec![]),
        (auth(None, None, pass), vec!["carol@shown.test"]),
        (auth(None, Some("shown.test"), fail), vec!["carol@shown.test"]),
        (auth(Some("mail.sender.test"), None, fail), vec!["bob@mail.sender.test"]),
        (auth(Some("mail.sender.test"), None, pass), vec!["carol@shown.test", "bob@mail.sender.test"]),
    ] {
        assert_eq!(vouched_writers(&auth, BOB, shown), expected, "{auth:?}");
    }

    let same = vouched_writers(&auth(Some("mail.sender.test"), None, pass), BOB, Some("bob@mail.sender.test"));
    assert_eq!(same, ["bob@mail.sender.test"]);
}
