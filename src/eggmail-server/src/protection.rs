pub mod quarantine;
pub mod virus_scan;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_mime::inserted_text::{InsertAt, InsertedText, insert_text};
use eggmail_mime::{MessageHeaderEditor, header_names};
use eggmail_storage::records::{RuleDirection, SenderRule};
use eggmail_storage::rules::inbound_routing::ascii_domain;
use eggmail_storage::stores::config::ConfigStore;
use uuid::Uuid;

use self::quarantine::HeldBecause;
use self::virus_scan::{ScanResult, VirusScanner};
use crate::change_signal::ChangeSignal;
use crate::company_policy::{CompanyPolicy, DangerousFileRule};
use crate::error::Result;
use crate::mail_rules::{CompanyAction, CompanyMailRule, MessageFacts};
use crate::mailboxes::mail_content::MailContent;
use crate::mailboxes::own_addresses::comparable;
use crate::settings::virus_scan::InfectedMailRule;
use crate::tenant_cache::TenantCache;

const LOG_SOURCE: &str = "protection";
const KEPT_FOR: Duration = Duration::from_secs(30);
const BLOCKED: &str = "This company does not accept mail from you";
const VIRUS: &str = "The message carries a virus";
const DANGEROUS: &str = "The message carries a file of a kind this company does not accept";

#[derive(Debug, Clone)]
struct NamedRule {
    name: String,
    rule: CompanyMailRule,
}

#[derive(Debug)]
pub struct CompanyRules {
    pub policy: CompanyPolicy,
    own_domains: HashSet<String>,
    incoming: Vec<NamedRule>,
    outgoing: Vec<NamedRule>,
    senders: Vec<SenderRule>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompanyVerdict {
    pub refusal: Option<String>,
    pub must_come_later: bool,
    pub held: Option<HeldBecause>,
    pub is_spam: bool,
    pub is_trusted: bool,
    pub is_external: bool,
    pub copies_to: Vec<String>,
    texts: Vec<AddedText>,
    subject_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct AddedText {
    at: InsertAt,
    text: String,
    html: String,
}

pub struct Protection {
    config: ConfigStore,
    rules: TenantCache<Arc<CompanyRules>>,
    scanner: Option<Arc<VirusScanner>>,
    log: Arc<dyn MtaLog>,
}

impl CompanyRules {
    pub fn is_own_domain(&self, address: &str) -> bool {
        address.rsplit_once('@').is_some_and(|(_, domain)| self.own_domains.contains(&ascii_domain(domain)))
    }

    fn sender_rule(&self, sender: &str, shown_from: Option<&str>) -> Option<bool> {
        verdict_on_sender(&self.senders, sender, shown_from)
    }
}

pub fn verdict_on_sender(rules: &[SenderRule], sender: &str, shown_from: Option<&str>) -> Option<bool> {
    let addresses = [Some(sender), shown_from].into_iter().flatten().map(comparable).collect::<Vec<_>>();
    let fits = |rule: &&SenderRule| addresses.iter().any(|address| fits_pattern(address, &rule.pattern));
    let blocked = rules.iter().filter(|rule| !rule.is_trusted).any(|rule| fits(&rule));
    let trusted = rules.iter().filter(|rule| rule.is_trusted).any(|rule| fits(&rule));
    match (trusted, blocked) {
        (true, _) => Some(true),
        (false, true) => Some(false),
        (false, false) => None,
    }
}

fn fits_pattern(address: &str, pattern: &str) -> bool {
    match pattern.rsplit_once('@') {
        Some((name, _)) if !name.is_empty() => comparable(pattern) == address,
        _ => {
            let domain = ascii_domain(pattern.trim_start_matches('@'));
            let own = address.rsplit_once('@').map(|(_, own)| own).unwrap_or_default();
            own == domain || own.strip_suffix(&domain).is_some_and(|rest| rest.ends_with('.'))
        }
    }
}

impl CompanyVerdict {
    pub fn edit(&self, raw: &Bytes) -> Bytes {
        if self.texts.is_empty() && self.subject_note.is_none() {
            return raw.clone();
        }

        let inserted: Vec<InsertedText<'_>> = self
            .texts
            .iter()
            .map(|added| InsertedText { at: added.at, text: &added.text, html: &added.html })
            .collect();
        let with_texts = insert_text(raw, &inserted).map_or_else(|| raw.clone(), Bytes::from);
        self.subject_note.as_deref().and_then(|note| with_subject_note(&with_texts, note)).unwrap_or(with_texts)
    }

    fn take(&mut self, name: &str, action: &CompanyAction) {
        match action {
            CompanyAction::Refuse { text } => {
                self.refusal.get_or_insert_with(|| text.clone());
            }
            CompanyAction::Hold => {
                self.held.get_or_insert_with(|| HeldBecause::rule(name));
            }
            CompanyAction::TreatAsSpam => self.is_spam = true,
            CompanyAction::AddText { at_top, text } => {
                let at = if *at_top { InsertAt::Top } else { InsertAt::Bottom };
                self.texts.push(AddedText { at, text: text.clone(), html: html_of(text) });
            }
            CompanyAction::AddToSubject { text } => {
                self.subject_note.get_or_insert_with(|| text.clone());
            }
            CompanyAction::CopyTo { addresses } => self.copies_to.extend(addresses.iter().cloned()),
        }
    }
}

impl Protection {
    pub fn new(
        config: ConfigStore,
        scanner: Option<Arc<VirusScanner>>,
        changes: Arc<ChangeSignal>,
        clock: Arc<dyn Clock>,
        log: Arc<dyn MtaLog>,
    ) -> Self {
        Self { config, rules: TenantCache::new(KEPT_FOR, clock, changes), scanner, log }
    }

    pub async fn rules_of(&self, tenant_id: Uuid) -> Result<Arc<CompanyRules>> {
        self.rules.get_or_load(tenant_id, self.load(tenant_id)).await
    }

    async fn load(&self, tenant_id: Uuid) -> Result<Arc<CompanyRules>> {
        let policy = self.config.tenant(tenant_id).await?.map(|tenant| CompanyPolicy::of(&tenant)).unwrap_or_default();
        let domains = self.config.domains(Some(tenant_id)).await?;
        let (mut incoming, mut outgoing) = (Vec::new(), Vec::new());
        for stored in self.config.company_rules(tenant_id).await?.into_iter().filter(|rule| rule.enabled) {
            match serde_json::from_str(&stored.rule_json) {
                Ok(rule) => {
                    let named = NamedRule { name: stored.name, rule };
                    if stored.direction == RuleDirection::Incoming { &mut incoming } else { &mut outgoing }.push(named);
                }
                Err(error) => {
                    let message = format!("mail rule {} of a company cannot be read and is skipped", stored.name);
                    self.log.write(LogLevel::Error, LOG_SOURCE, &message, Some(&error));
                }
            }
        }

        Ok(Arc::new(CompanyRules {
            policy,
            own_domains: domains.iter().map(|domain| ascii_domain(&domain.name)).collect(),
            incoming,
            outgoing,
            senders: self.config.sender_rules(tenant_id, None).await?,
        }))
    }

    pub async fn scan(&self, message: &Bytes) -> ScanResult {
        match &self.scanner {
            Some(scanner) => scanner.scan(message).await,
            None => ScanResult::Clean,
        }
    }

    pub fn judge_incoming(
        &self,
        rules: &CompanyRules,
        content: &MailContent,
        sender: &str,
        is_vouched: bool,
        scan: &ScanResult,
    ) -> CompanyVerdict {
        let shown_from = content.from_address.as_deref();
        let is_external = !(is_vouched && rules.is_own_domain(shown_from.unwrap_or(sender)));
        let mut verdict = CompanyVerdict { is_external, ..CompanyVerdict::default() };
        self.judge_files(&rules.policy, content, scan, &mut verdict);
        match rules.sender_rule(sender, shown_from) {
            Some(true) => verdict.is_trusted = is_vouched,
            Some(false) => verdict.refusal = Some(BLOCKED.to_owned()),
            None => {}
        }

        run(&rules.incoming, &MessageFacts::new(content, Some(sender), is_external), &mut verdict);
        verdict
    }

    pub fn judge_outgoing(&self, rules: &CompanyRules, content: &MailContent, scan: &ScanResult) -> CompanyVerdict {
        let is_external = content.addresses.recipients().any(|entry| !rules.is_own_domain(&entry.address));
        let mut verdict = CompanyVerdict { is_external, ..CompanyVerdict::default() };
        match scan {
            ScanResult::Clean => {}
            ScanResult::Infected(_) => verdict.refusal = Some(VIRUS.to_owned()),
            ScanResult::TryLater => verdict.must_come_later = true,
        }

        run(&rules.outgoing, &MessageFacts::new(content, None, is_external), &mut verdict);
        verdict
    }

    fn judge_files(
        &self,
        policy: &CompanyPolicy,
        content: &MailContent,
        scan: &ScanResult,
        verdict: &mut CompanyVerdict,
    ) {
        match scan {
            ScanResult::Clean => {}
            ScanResult::TryLater => verdict.must_come_later = true,
            ScanResult::Infected(name) => {
                let refuses =
                    self.scanner.as_ref().is_some_and(|scanner| scanner.infected_mail == InfectedMailRule::Refuse);
                if refuses {
                    verdict.refusal = Some(VIRUS.to_owned());
                } else {
                    verdict.held = Some(HeldBecause::virus(name));
                }

                return;
            }
        }

        if let Some(file) = content.file_names.iter().find(|name| policy.is_dangerous(name)) {
            match policy.dangerous_files {
                DangerousFileRule::Deliver => {}
                DangerousFileRule::Hold => verdict.held = Some(HeldBecause::dangerous_file(file)),
                DangerousFileRule::Refuse => verdict.refusal = Some(DANGEROUS.to_owned()),
            }
        }
    }
}

fn run(rules: &[NamedRule], facts: &MessageFacts<'_>, verdict: &mut CompanyVerdict) {
    for NamedRule { name, rule } in rules {
        if rule.applies_to(facts) {
            for action in &rule.actions {
                verdict.take(name, action);
            }

            if rule.stops {
                return;
            }
        }
    }
}

fn html_of(text: &str) -> String {
    let escaped = text.trim().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!("<div style=\"margin:12px 0\">{}</div>", escaped.replace('\n', "<br>"))
}

fn with_subject_note(raw: &Bytes, note: &str) -> Option<Bytes> {
    let headers = eggmail_mime::HeaderList::parse(raw);
    let subject = headers.first(eggmail_mime::HeaderId::Subject)?;
    let subject = eggmail_mime::encoded_words::decode(&subject.value_up_to(16 * 1024)).into_owned();
    if subject.contains(note) {
        return None;
    }

    let mut editor = MessageHeaderEditor::new(raw);
    let noted = format!("{note} {}", subject.trim());
    let written = eggmail_mime::encoded_words::encode(&noted, eggmail_mime::encoded_words::LongWords::Encode);
    editor.replace(header_names::SUBJECT, &written, false).ok()?;
    Some(editor.to_bytes().into())
}

#[cfg(test)]
mod tests;
