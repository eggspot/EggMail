use eggmail_storage::records::{MailDestination, MailFlags, MailFolderRole, MailLabel, MailRule, SenderRule};

use super::preferences::{Forwarding, allowed_targets};
use crate::api::query::parse_id;
use crate::mail_rules::{MessageFacts, PersonalAction, PersonalRule, actions_for};
use crate::protection::{CompanyRules, verdict_on_sender};

#[derive(Debug, Clone, PartialEq)]
pub struct DeliveryPlan {
    pub destination: MailDestination,
    pub flags: MailFlags,
    pub keywords: Vec<String>,
    pub forward_to: Vec<String>,
    pub is_spam: bool,
}

pub struct Wishes<'w> {
    pub rules: &'w [MailRule],
    pub senders: &'w [SenderRule],
    pub labels: &'w [MailLabel],
    pub forwarding: &'w Forwarding,
}

pub struct Arrival<'a> {
    pub facts: &'a MessageFacts<'a>,
    pub sender: &'a str,
    pub shown_from: Option<&'a str>,
    pub is_vouched: bool,
    pub is_spam: bool,
}

pub fn plan(arrival: &Arrival<'_>, wishes: &Wishes<'_>, company: &CompanyRules) -> DeliveryPlan {
    let on_sender = verdict_on_sender(wishes.senders, arrival.sender, arrival.shown_from);
    let rules: Vec<PersonalRule> = wishes
        .rules
        .iter()
        .filter(|rule| rule.enabled)
        .filter_map(|rule| serde_json::from_str(&rule.rule_json).ok())
        .collect();
    let actions = actions_for(&rules, arrival.facts);
    let is_wanted = (on_sender == Some(true) && arrival.is_vouched) || actions.contains(&&PersonalAction::NeverSpam);
    let is_spam = on_sender == Some(false) || (arrival.is_spam && !is_wanted);
    let mut plan = DeliveryPlan {
        destination: MailDestination::Role(if is_spam { MailFolderRole::Spam } else { MailFolderRole::Inbox }),
        flags: MailFlags::NONE,
        keywords: Vec::new(),
        forward_to: Vec::new(),
        is_spam,
    };
    if is_spam {
        return plan;
    }

    let mut targets = wishes.forwarding.addresses.clone();
    for action in actions {
        match action {
            PersonalAction::MoveTo { folder_id } => {
                if let Some(id) = parse_id(folder_id) {
                    plan.destination = MailDestination::Folder(id);
                }
            }
            PersonalAction::Delete => plan.destination = MailDestination::Role(MailFolderRole::Trash),
            PersonalAction::MarkRead => plan.flags |= MailFlags::SEEN,
            PersonalAction::Flag => plan.flags |= MailFlags::FLAGGED,
            PersonalAction::Label { label_id } => {
                let id = parse_id(label_id);
                let label = wishes.labels.iter().find(|label| Some(label.id) == id);
                plan.keywords.extend(label.map(|label| label.keyword.clone()));
            }
            PersonalAction::Forward { addresses } => targets.extend(addresses.iter().cloned()),
            PersonalAction::NeverSpam => {}
        }
    }

    plan.forward_to = allowed_targets(company, targets);
    let is_forwarded_only = !wishes.forwarding.addresses.is_empty()
        && !wishes.forwarding.keeps_copy
        && !allowed_targets(company, wishes.forwarding.addresses.clone()).is_empty();
    if is_forwarded_only && plan.destination == MailDestination::Role(MailFolderRole::Inbox) {
        plan.destination = MailDestination::Role(MailFolderRole::Trash);
        plan.flags |= MailFlags::SEEN;
    }

    plan
}
