use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use eggmail_auth::authentication_results::{AuthenticationResults, MethodResult};
use eggmail_auth::dmarc::{DkimOutcome, DmarcEvaluator, DmarcInput, SpfOutcome};
use eggmail_auth::spf::{SpfEvaluator, SpfIdentity, SpfOptions};
use eggmail_dkim::{
    Canonicalization, DkimResult, DkimSigner, DkimVerifier, SignerOptions, SigningKey, VerifierOptions,
    authentication_results, dns_record,
};
use eggmail_testkit::{ManualClock, StaticDns};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::zone::add_line;

type Settings = HashMap<String, String>;

#[derive(Default)]
struct Fixture {
    title: String,
    settings: Settings,
    zone: Vec<String>,
    message: String,
    signings: Vec<Settings>,
    edits: Vec<(String, String)>,
    expected: String,
}

impl Fixture {
    fn parse(text: &str) -> Self {
        let mut fixture = Self::default();
        let mut section = String::new();
        for line in text.lines() {
            if let Some(header) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
                fixture.open_section(header, &mut section);
            } else {
                fixture.add_line(&section, line);
            }
        }

        fixture
    }

    fn open_section(&mut self, header: &str, section: &mut String) {
        let mut words = header.split_whitespace();
        *section = words.next().expect("a section name").to_owned();
        if section.as_str() == "sign" {
            let settings = words.map(|word| word.split_once('=').expect("name=value"));
            self.signings.push(settings.map(|(name, value)| (name.to_owned(), value.to_owned())).collect());
        }
    }

    fn add_line(&mut self, section: &str, line: &str) {
        match section {
            "" => match line.strip_prefix('#') {
                Some(title) => self.title.push_str(title.trim()),
                None => self.settings.extend(split_trimmed(line, ":")),
            },
            "zone" if !line.is_empty() => self.zone.push(line.to_owned()),
            "message" => self.message.push_str(&format!("{line}\r\n")),
            "edit" => {
                let edit = line.strip_prefix("replace:").and_then(|edit| split_trimmed(edit, "=>"));
                self.edits.extend(edit.map(|(from, to)| (unescape(&from), unescape(&to))));
            }
            "expect" => self.expected.push_str(line),
            _ => assert!(line.is_empty(), "an unexpected line in [{section}]: {line}"),
        }
    }

    fn setting(&self, name: &str) -> &str {
        self.settings.get(name).unwrap_or_else(|| panic!("no {name} in {:?}", self.title))
    }

    fn clock(&self, names: &[&str]) -> Arc<ManualClock> {
        let text =
            names.iter().find_map(|name| self.settings.get(*name)).map_or("2026-10-12T12:00:00Z", String::as_str);
        Arc::new(ManualClock::starting_at(OffsetDateTime::parse(text, &Rfc3339).expect("a time")))
    }
}

fn split_trimmed(line: &str, separator: &str) -> Option<(String, String)> {
    line.split_once(separator).map(|(first, second)| (first.trim().to_owned(), second.trim().to_owned()))
}

fn unescape(text: &str) -> String {
    text.replace(r"\r\n", "\r\n").replace(r"\t", "\t").replace(r"\s", " ")
}

fn fixture_directory() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn all_fixtures() -> Vec<(String, Fixture)> {
    let mut paths: Vec<PathBuf> = fs::read_dir(fixture_directory().join("authentication_results"))
        .expect("the fixture directory")
        .map(|entry| entry.expect("a directory entry").path())
        .collect();
    paths.sort();
    let load = |path: PathBuf| {
        let text = fs::read_to_string(&path).expect("a readable fixture");
        (path.display().to_string(), Fixture::parse(&text))
    };
    paths.into_iter().map(load).collect()
}

pub(crate) fn test_key() -> SigningKey {
    let key = fs::read_to_string(fixture_directory().join("keys/test-rsa-2048.key")).expect("the test key");
    SigningKey::from_pem(&key).expect("a usable key")
}

fn signed_message(fixture: &Fixture, dns: &StaticDns) -> String {
    let key = test_key();
    let mut message = fixture.message.clone();
    for signing in &fixture.signings {
        let (domain, selector) = (&signing["domain"], &signing["selector"]);
        if signing.get("publish").is_none_or(|publish| publish == "yes") {
            let record = dns_record::value(&key.public_key_base64().expect("a public key"));
            dns.txt(&dns_record::name(domain, selector), &record);
        }

        let canonicalization = signing.get("canon").map_or("relaxed/relaxed", String::as_str);
        let (header, body) = canonicalization.split_once('/').expect("header/body");
        let options = SignerOptions {
            header_canonicalization: Canonicalization::parse(header).expect("a canonicalization"),
            body_canonicalization: Canonicalization::parse(body).expect("a canonicalization"),
            identity: signing.get("identity").cloned(),
            lifetime: signing.get("lifetime").map(|seconds| Duration::from_secs(seconds.parse().expect("a number"))),
            ..SignerOptions::new(domain, selector)
        };
        let signer =
            DkimSigner::new(options, key.clone(), fixture.clock(&["signed-at", "now"])).expect("valid options");
        let signature = signer.signature_of(message.as_bytes()).expect("a signature");
        message.insert_str(0, std::str::from_utf8(&signature).expect("an ASCII header"));
    }

    message
}

fn from_domain(message: &str) -> &str {
    let field = message.lines().find(|line| line.starts_with("From:")).expect("a From header");
    let (_, domain) = field.rsplit_once('@').expect("an address");
    domain.trim_end_matches('>')
}

fn passed_signatures(results: &[DkimResult]) -> Vec<DkimOutcome> {
    let passed = results.iter().filter(|result| result.is_pass());
    passed
        .filter_map(|result| {
            let domain = result.domain.clone()?;
            Some(DkimOutcome { domain, selector: result.selector.clone(), has_passed: true })
        })
        .collect()
}

async fn receive(fixture: &Fixture) -> AuthenticationResults {
    let dns = StaticDns::default();
    for line in &fixture.zone {
        add_line(&dns, line);
    }

    let mut message = signed_message(fixture, &dns);
    for (from, to) in &fixture.edits {
        assert!(message.contains(from), "nothing to replace in {:?}", fixture.title);
        message = message.replace(from, to);
    }

    let dns = Arc::new(dns);
    let clock = fixture.clock(&["now"]);
    let (helo, mail_from) = (fixture.setting("helo"), fixture.setting("mail-from"));
    let client_ip = fixture.setting("client-ip").parse().expect("an IP address");
    let spf = SpfEvaluator::new(dns.clone(), clock.clone(), SpfOptions::default())
        .check_session(client_ip, helo, Some(mail_from))
        .await;
    let dkim = DkimVerifier::new(dns.clone(), clock, VerifierOptions::default()).verify(message.as_bytes()).await;
    let spf_domain = mail_from.rsplit_once('@').map_or(helo, |(_, domain)| domain);
    let input = DmarcInput {
        from_domain: from_domain(&message).to_owned(),
        spf: SpfOutcome { status: spf.effective().status, domain: Some(spf_domain.to_owned()) },
        dkim: passed_signatures(&dkim),
    };
    let dmarc = DmarcEvaluator::new(dns).evaluate(&input).await;

    let (identity, checked) =
        if mail_from.is_empty() { (SpfIdentity::Helo, helo) } else { (SpfIdentity::MailFrom, mail_from) };
    let mut results = AuthenticationResults::new(fixture.setting("authserv-id"));
    results.results.push(MethodResult::for_spf(spf.effective().status, identity, checked));
    let clauses = authentication_results::format_all(&dkim);
    results.results.extend(clauses.iter().map(|clause| clause.parse().expect("a valid clause")));
    results.results.push(MethodResult::for_dmarc(&dmarc));
    results
}

fn unfolded(field_body: &str) -> String {
    let lines: Vec<&str> = field_body.split("\r\n").map(|line| line.trim_start_matches([' ', '\t'])).collect();
    lines.join(" ")
}

#[tokio::test]
async fn a_receiver_writes_the_expected_authentication_results() {
    let mut failures = Vec::new();
    for (name, fixture) in all_fixtures() {
        let results = receive(&fixture).await;
        let body = results.to_field_body();
        let actual = unfolded(&body);
        if actual != fixture.expected {
            failures.push(format!("{name}\n  expected: {}\n  actual:   {actual}", fixture.expected));
        }

        assert_eq!(body.parse().as_ref(), Ok(&results), "{name}");
    }

    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn there_are_at_least_a_dozen_fixtures_and_each_says_what_it_shows() {
    let fixtures = all_fixtures();
    assert!(fixtures.len() >= 12, "only {} fixtures", fixtures.len());
    for (name, fixture) in fixtures {
        assert!(!fixture.title.is_empty(), "{name} has no title");
    }
}
