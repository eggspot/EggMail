use eggmail_auth::PublicSuffixList;
use eggmail_auth::dmarc::{DmarcEvaluation, DmarcInput, DmarcStatus};
use eggmail_auth::spf::SpfStatus;

use crate::dmarc::support::{evaluate, input_with_dkim, input_with_spf};

async fn evaluate_with_modes(tags: &str, message: &DmarcInput) -> DmarcEvaluation {
    evaluate(&[&format!("_dmarc.example.com TXT v=DMARC1; p=reject; {tags}")], message).await
}

fn expected_status(is_aligned: bool) -> DmarcStatus {
    if is_aligned { DmarcStatus::Pass } else { DmarcStatus::Fail }
}

#[tokio::test]
async fn section_3_1_1_a_parent_domain_signature_aligns_only_in_relaxed_mode() {
    let message = input_with_dkim("news.example.com", &[("example.com", true)]);
    for (tags, is_aligned) in [("adkim=r", true), ("adkim=s", false)] {
        let evaluation = evaluate_with_modes(tags, &message).await;
        assert_eq!(evaluation.status, expected_status(is_aligned), "{tags}");
        assert_eq!(evaluation.dkim.map(|dkim| dkim.is_aligned), Some(is_aligned), "{tags}");
    }
}

#[tokio::test]
async fn section_3_1_1_a_signature_by_a_top_level_domain_never_aligns() {
    let message = input_with_dkim("example.com", &[("com", true)]);
    for tags in ["adkim=r", "adkim=s"] {
        assert_eq!(evaluate_with_modes(tags, &message).await.status, DmarcStatus::Fail, "{tags}");
    }
}

#[tokio::test]
async fn section_3_1_1_any_aligned_signature_that_verifies_is_enough() {
    let signatures = [("lists.example.org", true), ("example.com", false), ("mail.example.com", true)];
    let message = input_with_dkim("example.com", &signatures);
    assert_eq!(evaluate_with_modes("adkim=r", &message).await.status, DmarcStatus::Pass);
    assert_eq!(evaluate_with_modes("adkim=s", &message).await.status, DmarcStatus::Fail);
}

#[tokio::test]
async fn section_3_1_2_a_bounce_subdomain_aligns_only_in_relaxed_mode() {
    let message = input_with_spf("example.com", SpfStatus::Pass, "cbg.bounces.example.com");
    for (tags, is_aligned) in [("aspf=r", true), ("aspf=s", false)] {
        let evaluation = evaluate_with_modes(tags, &message).await;
        assert_eq!(evaluation.status, expected_status(is_aligned), "{tags}");
        assert_eq!(evaluation.spf.map(|spf| spf.is_aligned), Some(is_aligned), "{tags}");
    }
}

#[test]
fn section_3_2_organizational_domains() {
    let cases = [
        ("a.b.c.d.example.com", "example.com"),
        ("example.com", "example.com"),
        ("www.example.co.uk", "example.co.uk"),
        ("example.co.uk", "example.co.uk"),
        ("deep.sub.city.kobe.jp", "city.kobe.jp"),
    ];
    for (domain, expected) in cases {
        assert_eq!(PublicSuffixList::bundled().organizational_domain(domain), expected, "{domain}");
    }
}
