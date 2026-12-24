use std::ops::Range;

use eggmail_auth::spf::{SpfOptions, SpfStatus};
use eggmail_testkit::StaticDns;

use crate::spf::support::{evaluator_with, request};
use crate::zone::add_line;

mod addresses;
mod expansion;
mod records;
mod references;

const DEFAULT_TEXT: &str = "domain of example.com does not designate 192.0.2.3 as permitted sender";

struct Case {
    name: &'static str,
    zone: Vec<String>,
    client_ip: String,
    domain: String,
    sender: String,
    explanation: Option<String>,
    status: SpfStatus,
    matched: Option<String>,
}

impl Case {
    fn with(mut self, line: impl Into<String>) -> Self {
        self.zone.push(line.into());
        self
    }

    fn with_all(mut self, lines: Vec<String>) -> Self {
        self.zone.extend(lines);
        self
    }

    fn with_client(self, client_ip: &str) -> Self {
        Self { client_ip: client_ip.to_owned(), ..self }
    }

    fn with_domain(self, domain: &str) -> Self {
        Self { domain: domain.to_owned(), ..self }
    }

    fn with_sender(self, sender: &str) -> Self {
        Self { sender: sender.to_owned(), ..self }
    }

    fn explained_as(self, explanation: &str) -> Self {
        Self { explanation: Some(explanation.to_owned()), ..self }
    }

    fn matches(self, status: SpfStatus, mechanism: &str) -> Self {
        Self { status, matched: Some(mechanism.to_owned()), ..self }
    }

    fn ends_in(self, status: SpfStatus) -> Self {
        Self { status, matched: None, ..self }
    }

    async fn failure(&self) -> Option<String> {
        let dns = StaticDns::default();
        for line in &self.zone {
            add_line(&dns, line);
        }

        let result = evaluator_with(dns, SpfOptions::default())
            .check(&request(&self.client_ip, &self.domain, &self.sender))
            .await;
        let is_expected = result.status == self.status
            && result.matched_mechanism == self.matched
            && (self.explanation.is_none() || result.explanation == self.explanation);
        (!is_expected).then(|| {
            let (status, matched, explanation) = (self.status, &self.matched, &self.explanation);
            format!("{}: expected {status:?} {matched:?} {explanation:?}, got {result:?}", self.name)
        })
    }
}

fn bare_case(name: &'static str) -> Case {
    Case {
        name,
        zone: Vec::new(),
        client_ip: "192.0.2.3".to_owned(),
        domain: "example.com".to_owned(),
        sender: "user@example.com".to_owned(),
        explanation: None,
        status: SpfStatus::None,
        matched: None,
    }
}

fn case(name: &'static str, terms: impl AsRef<str>) -> Case {
    bare_case(name).with(format!("example.com TXT v=spf1 {}", terms.as_ref()))
}

async fn check_all<const COUNT: usize>(cases: [Case; COUNT]) {
    let mut failures = Vec::new();
    for case in cases {
        failures.extend(case.failure().await);
    }

    assert!(failures.is_empty(), "{} of {COUNT} cases failed:\n{}", failures.len(), failures.join("\n"));
}

fn numbered(numbers: Range<usize>, line: impl Fn(usize) -> String) -> Vec<String> {
    numbers.map(line).collect()
}

fn include_terms(count: usize) -> String {
    numbered(0..count, |i| format!("include:i{i}.example.org")).join(" ")
}

fn include_targets(count: usize) -> Vec<String> {
    numbered(0..count, |i| format!("i{i}.example.org TXT v=spf1 -all"))
}

fn includes_of_hosts(count: usize) -> Vec<String> {
    numbered(0..count, |i| format!("i{i}.example.org TXT v=spf1 a:h{i}.example.org -all"))
}

fn a_terms(count: usize) -> String {
    numbered(0..count, |i| format!("a:h{i}.example.org")).join(" ")
}

fn hosts(count: usize) -> Vec<String> {
    numbered(0..count, |i| format!("h{i}.example.org A 198.51.100.{}", i + 1))
}

fn mail_exchangers(count: usize) -> Vec<String> {
    let mut lines = numbered(0..count, |i| format!("example.com MX {} mail{i}.example.com", 10 + i));
    lines.extend(numbered(0..count, |i| format!("mail{i}.example.com A {}", address_of_last(i, count))));
    lines
}

fn reverse_names(count: usize) -> Vec<String> {
    let mut lines = numbered(0..count, |i| format!("3.2.0.192.in-addr.arpa PTR h{i}.example.com"));
    lines.extend(numbered(0..count, |i| format!("h{i}.example.com A {}", address_of_last(i, count))));
    lines
}

fn address_of_last(index: usize, count: usize) -> String {
    if index + 1 == count { "192.0.2.3".to_owned() } else { format!("198.51.100.{}", index + 1) }
}
