use std::collections::HashSet;
use std::sync::Arc;

use bytes::Bytes;
use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::{BoxFuture, ids};
use eggmail_mime::{HeaderList, MessageHeaderEditor};
use eggmail_storage::Storage;
use eggmail_storage::records::{
    GroupWriters, InboundActionKind, InboundAuthResults, InboundDmarcDisposition, InboundMessage, InboundMessageDraft,
    InboundVerdict, MailDestination, MailFlags, MailFolderRole, MailGroup, MailGroupMember, MailMessage,
    MailMessageKind, MailStoreResult, Mailbox, MailboxStatus, NewMailMessage, Tenant,
};
use eggmail_webhooks::events::{self, NotifiedUser, ReceivedMail};
use time::OffsetDateTime;
use uuid::Uuid;

use super::automatic_replies::AutomaticReplies;
use super::delivery_plan::{Arrival, DeliveryPlan, Wishes, plan};
use super::invitations::follow_invitation;
use super::mail_content::{MailContent, Placement};
use super::mail_writer::MailWriter;
use super::metrics;
use super::own_addresses::comparable;
use super::preferences::{AutoReply, Forwarding};
use super::quotas::MailboxQuotas;
use super::received_verdict::ReceivedVerdict;
use crate::error::{Result, ServerError};
use crate::gateway::sender_trust::vouches_for_sender;
use crate::ingest::Wake;
use crate::mail_rules::MessageFacts;
use crate::personal_collections::PersonalCollections;
use crate::platform_events::PlatformEvents;
use crate::protection::quarantine::{HeldBecause, HeldFor, HeldNote};
use crate::protection::virus_scan::ScanResult;
use crate::protection::{CompanyRules, CompanyVerdict, Protection};
use crate::web_push::WebPush;

const LOG_SOURCE: &str = "mailboxes";
const DEEPEST_GROUP: usize = 3;
const MOST_FORWARD_TARGETS: usize = 50;
const NOT_A_WRITER: &str = "Only people this group knows may write to it";

#[derive(Debug, Clone)]
pub struct ArrivedMail {
    pub content: MailContent,
    pub received_at: OffsetDateTime,
    pub is_spam: bool,
    pub verdict_json: Option<String>,
    pub envelope: ArrivedEnvelope,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArrivedEnvelope {
    pub sender: String,
    pub remote_address: String,
    pub helo: Option<String>,
    pub tls_used: bool,
    pub auth: InboundAuthResults,
}

#[derive(Debug, Clone)]
pub enum LocalPlace {
    Mailbox(Arc<Mailbox>),
    Group(Arc<MailGroup>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalRefusal {
    NotAccepted(String),
    TryLater,
}

impl LocalPlace {
    pub fn tenant_id(&self) -> Uuid {
        match self {
            Self::Mailbox(mailbox) => mailbox.tenant_id,
            Self::Group(group) => group.tenant_id,
        }
    }

    pub fn id(&self) -> Uuid {
        match self {
            Self::Mailbox(mailbox) => mailbox.id,
            Self::Group(group) => group.id,
        }
    }

    fn domain_id(&self) -> Uuid {
        match self {
            Self::Mailbox(mailbox) => mailbox.domain_id,
            Self::Group(group) => group.domain_id,
        }
    }

    fn address(&self) -> &str {
        match self {
            Self::Mailbox(mailbox) => &mailbox.address,
            Self::Group(group) => &group.address,
        }
    }

    fn held_for(&self) -> HeldFor {
        match self {
            Self::Mailbox(_) => HeldFor::Mailbox,
            Self::Group(_) => HeldFor::Group,
        }
    }
}

impl ArrivedEnvelope {
    pub fn unknown(sender: String) -> Self {
        Self {
            sender,
            remote_address: String::new(),
            helo: None,
            tls_used: false,
            auth: InboundAuthResults::NOT_CHECKED,
        }
    }

    fn of_message(message: &InboundMessage) -> Self {
        Self {
            sender: message.envelope_from.clone(),
            remote_address: message.remote_address.clone(),
            helo: message.helo.clone(),
            tls_used: message.tls_used,
            auth: message.auth.clone(),
        }
    }

    fn is_vouched(&self) -> bool {
        self.auth.dmarc == InboundVerdict::Pass || vouches_for_sender(&self.auth, &self.sender)
    }
}

impl ArrivedMail {
    fn with_raw(&self, raw: Bytes) -> Self {
        Self { content: MailContent::read(raw), ..self.clone() }
    }
}

pub struct MailboxDeliveryServices {
    pub storage: Arc<Storage>,
    pub writer: MailWriter,
    pub platform: PlatformEvents,
    pub log: Arc<dyn MtaLog>,
    pub quotas: MailboxQuotas,
    pub protection: Arc<Protection>,
    pub replies: AutomaticReplies,
    pub wake_actions: Wake,
    pub push: Arc<WebPush>,
    pub collections: PersonalCollections,
    pub clock: Arc<dyn Clock>,
}

#[derive(Clone)]
pub struct MailboxDelivery {
    services: Arc<MailboxDeliveryServices>,
}

#[derive(Clone, Copy)]
struct GroupVisit<'v> {
    rules: &'v CompanyRules,
    is_vouched: bool,
    is_approved: bool,
    depth: usize,
}

struct Follow {
    forward_to: Vec<String>,
    reply: Option<AutoReply>,
}

impl MailboxDelivery {
    pub fn new(services: MailboxDeliveryServices) -> Self {
        Self { services: Arc::new(services) }
    }

    pub fn replies(&self) -> &AutomaticReplies {
        &self.services.replies
    }

    pub fn protection(&self) -> &Protection {
        &self.services.protection
    }

    pub async fn has_room_for(&self, mailbox: &Mailbox, bytes: u64) -> Result<bool> {
        self.services.quotas.has_room_for(mailbox, bytes).await
    }

    pub async fn deliver(
        &self,
        mail: &ArrivedMail,
        places: &[LocalPlace],
    ) -> Result<std::result::Result<usize, LocalRefusal>> {
        let protection = &self.services.protection;
        let scan = protection.scan(&mail.content.raw).await;
        let is_vouched = mail.envelope.is_vouched();
        let mut tenants: Vec<Uuid> = places.iter().map(LocalPlace::tenant_id).collect();
        tenants.sort_unstable();
        tenants.dedup();
        let mut judged = Vec::with_capacity(tenants.len());
        for tenant_id in tenants {
            let rules = protection.rules_of(tenant_id).await?;
            let sender = mail.envelope.sender.as_str();
            let verdict = protection.judge_incoming(&rules, &mail.content, sender, is_vouched, &scan);
            judged.push((tenant_id, rules, verdict));
        }

        if judged.iter().any(|(_, _, verdict)| verdict.must_come_later) {
            return Ok(Err(LocalRefusal::TryLater));
        }

        let refusals: Vec<&String> = judged.iter().filter_map(|(_, _, verdict)| verdict.refusal.as_ref()).collect();
        if refusals.len() == judged.len()
            && let Some(refusal) = refusals.first()
        {
            return Ok(Err(LocalRefusal::NotAccepted((*refusal).clone())));
        }

        let mut delivered = 0;
        for (tenant_id, rules, verdict) in &judged {
            let own = places.iter().filter(|place| place.tenant_id() == *tenant_id).cloned().collect::<Vec<_>>();
            if verdict.refusal.is_some() {
                self.note(&format!("a message for {} place(s) of one company was refused by its rules", own.len()));
                continue;
            }

            match self.deliver_in(mail, rules, verdict, &own, is_vouched).await? {
                Ok(count) => delivered += count,
                Err(refusal) if judged.len() == 1 => return Ok(Err(refusal)),
                Err(_) => {}
            }
        }

        Ok(Ok(delivered))
    }

    async fn deliver_in(
        &self,
        mail: &ArrivedMail,
        rules: &CompanyRules,
        verdict: &CompanyVerdict,
        places: &[LocalPlace],
        is_vouched: bool,
    ) -> Result<std::result::Result<usize, LocalRefusal>> {
        let edited = verdict.edit(&mail.content.raw);
        let mut mail = if edited == mail.content.raw { mail.clone() } else { mail.with_raw(edited) };
        mail.is_spam = (mail.is_spam && !verdict.is_trusted) || verdict.is_spam;
        if verdict.is_external && rules.policy.marks_external_senders {
            mail.verdict_json = Some(ReceivedVerdict::of_json(mail.verdict_json.as_deref()).marked_external());
        }

        if let Some(because) = &verdict.held {
            self.hold(&mail, places, because).await?;
            return Ok(Ok(places.len()));
        }

        let mailboxes: Vec<Arc<Mailbox>> = places.iter().filter_map(mailbox_in).collect();
        let copies: Vec<(Uuid, Arc<Mailbox>)> =
            mailboxes.iter().map(|mailbox| (ids::new_id_at(mail.received_at), Arc::clone(mailbox))).collect();
        self.add_received(&mail, &copies, rules, is_vouched).await?;
        let mut reached: HashSet<Uuid> = mailboxes.iter().map(|mailbox| mailbox.id).collect();
        let mut delivered = mailboxes.len();
        let visit = GroupVisit { rules, is_vouched, is_approved: false, depth: 0 };
        for group in places.iter().filter_map(group_in) {
            match self.deliver_to_group(&mail, &group, visit, &mut reached).await? {
                Ok(()) => delivered += 1,
                Err(refusal) if places.len() == 1 => return Ok(Err(refusal)),
                Err(_) => self.note(&format!("the group {} takes nothing from this sender", group.address)),
            }
        }

        if let Some(place) = places.first().filter(|_| !verdict.copies_to.is_empty()) {
            self.send_on(&mail, place, verdict.copies_to.clone(), is_vouched).await?;
        }

        Ok(Ok(delivered))
    }

    fn deliver_to_group<'d>(
        &'d self,
        mail: &'d ArrivedMail,
        group: &'d Arc<MailGroup>,
        visit: GroupVisit<'d>,
        reached: &'d mut HashSet<Uuid>,
    ) -> BoxFuture<'d, Result<std::result::Result<(), LocalRefusal>>> {
        let GroupVisit { rules, is_vouched, is_approved, depth } = visit;
        Box::pin(async move {
            let config = &self.services.storage.config;
            let members = config.mail_group_members(group.id).await?;
            let writer = comparable(&mail.envelope.sender);
            let may_write = is_approved || may_write(group, &members, &writer, is_vouched, rules);
            if !may_write {
                return Ok(Err(LocalRefusal::NotAccepted(NOT_A_WRITER.to_owned())));
            }

            let list_id = list_id_of(group);
            if carries_list_id(&mail.content.raw, &list_id) || depth > DEEPEST_GROUP {
                self.note(&format!("a message came back to the group {} and was dropped", group.address));
                return Ok(Ok(()));
            }

            let is_moderator =
                is_vouched && members.iter().any(|member| member.is_moderator && member.address == writer);
            if group.is_moderated && !is_approved && !is_moderator {
                self.hold(mail, &[LocalPlace::Group(Arc::clone(group))], &HeldBecause::moderation()).await?;
                return Ok(Ok(()));
            }

            let copy = mail.with_raw(with_list_headers(&mail.content.raw, group, &list_id)?);
            let (mut mailboxes, mut elsewhere) = (Vec::new(), Vec::new());
            for member in members.iter().filter(|member| member.address != writer) {
                if let Some(mailbox) = config.mailbox_by_address(&member.address).await? {
                    let is_new = mailbox.status == MailboxStatus::Active && reached.insert(mailbox.id);
                    if is_new && mailbox.tenant_id != group.tenant_id {
                        self.store_copy(&copy, Arc::new(mailbox), is_vouched).await?;
                    } else if is_new && self.has_room_for(&mailbox, copy.content.raw.len() as u64).await? {
                        mailboxes.push((ids::new_id_at(mail.received_at), Arc::new(mailbox)));
                    }
                } else if let Some(inner) = config.mail_group_by_address(&member.address).await?
                    && inner.tenant_id == group.tenant_id
                {
                    let inner = Arc::new(inner);
                    let visit = GroupVisit { is_approved: true, depth: depth + 1, ..visit };
                    let delivered = self.deliver_to_group(&copy, &inner, visit, reached).await?;
                    if delivered.is_err() {
                        self.note(&format!("the group {} takes nothing from {}", inner.address, group.address));
                    }
                } else {
                    elsewhere.push(member.address.clone());
                }
            }

            self.add_received(&copy, &mailboxes, rules, is_vouched).await?;
            self.forward(&copy, &LocalPlace::Group(Arc::clone(group)), elsewhere).await?;
            Ok(Ok(()))
        })
    }

    pub async fn deliver_once(&self, mail: &ArrivedMail, mailbox: &Mailbox, message_id: Uuid) -> Result<()> {
        if self.services.storage.mail.message(mailbox.id, message_id).await?.is_some() {
            return Ok(());
        }

        let rules = self.services.protection.rules_of(mailbox.tenant_id).await?;
        let is_vouched = mail.envelope.is_vouched();
        self.add_received(mail, &[(message_id, Arc::new(mailbox.clone()))], &rules, is_vouched).await
    }

    pub async fn release(&self, message: &InboundMessage, note: &HeldNote, raw: Bytes) -> Result<bool> {
        let config = &self.services.storage.config;
        let Some(place_id) = message.route_id else {
            return Ok(false);
        };
        let envelope = ArrivedEnvelope::of_message(message);
        let mail = ArrivedMail {
            content: MailContent::read(raw),
            received_at: message.received_at,
            is_spam: note.is_spam,
            verdict_json: Some(super::mail_content::json_of(&ReceivedVerdict::new(&message.auth, None, None))),
            envelope,
        };
        match note.held_for {
            HeldFor::Mailbox => {
                let mailbox = config.mailbox(place_id).await?;
                let mailbox = mailbox.filter(|mailbox| {
                    mailbox.tenant_id == message.tenant_id && mailbox.status != MailboxStatus::Deleted
                });
                let Some(mailbox) = mailbox else {
                    return Ok(false);
                };
                self.deliver_once(&mail, &mailbox, message.id).await?;
            }
            HeldFor::Group => {
                let Some(group) = config.mail_group(message.tenant_id, place_id).await?.map(Arc::new) else {
                    return Ok(false);
                };
                let rules = self.services.protection.rules_of(message.tenant_id).await?;
                let is_vouched = mail.envelope.is_vouched();
                let mut reached = HashSet::new();
                let visit = GroupVisit { rules: &rules, is_vouched, is_approved: true, depth: 0 };
                let delivered = self.deliver_to_group(&mail, &group, visit, &mut reached).await?;
                return Ok(delivered.is_ok());
            }
        }

        Ok(true)
    }

    async fn add_received(
        &self,
        mail: &ArrivedMail,
        copies: &[(Uuid, Arc<Mailbox>)],
        rules: &CompanyRules,
        is_vouched: bool,
    ) -> Result<()> {
        if copies.is_empty() {
            return Ok(());
        }

        let is_external = ReceivedVerdict::of_json(mail.verdict_json.as_deref()).is_external;
        let mut messages = Vec::with_capacity(copies.len());
        let mut plans = Vec::with_capacity(copies.len());
        for (id, mailbox) in copies {
            let (plan, follow) = self.plan_for(mail, mailbox, rules, is_vouched, is_external).await?;
            messages.push(new_message(mail, *id, mailbox, &plan, plan.destination));
            plans.push((plan, follow));
        }

        let results = self.services.writer.add(messages).await?;
        let mut growth = Vec::with_capacity(copies.len());
        for (((id, mailbox), result), (plan, follow)) in copies.iter().zip(results).zip(plans) {
            let result = match result {
                MailStoreResult::FolderNotFound => self.add_to_inbox(mail, *id, mailbox, &plan).await?,
                result => result,
            };
            let MailStoreResult::Stored(stored) = result else {
                return Err(ServerError::new("a mailbox has no folder for the mail it receives"));
            };
            metrics::RECEIVED.add_for(&[if plan.is_spam { "spam" } else { "inbox" }], 1);
            growth.push((&**mailbox, stored.size));
            if !plan.is_spam && !plan.flags.contains(MailFlags::SEEN) {
                self.announce(mailbox, &stored).await;
            }

            self.follow(mail, mailbox, follow, rules).await;
        }

        self.services.quotas.note_growth(&growth).await;
        Ok(())
    }

    async fn add_to_inbox(
        &self,
        mail: &ArrivedMail,
        id: Uuid,
        mailbox: &Mailbox,
        plan: &DeliveryPlan,
    ) -> Result<MailStoreResult> {
        let inbox = MailDestination::Role(MailFolderRole::Inbox);
        let results = self.services.writer.add(vec![new_message(mail, id, mailbox, plan, inbox)]).await?;
        Ok(results.into_iter().next().unwrap_or(MailStoreResult::FolderNotFound))
    }

    async fn plan_for(
        &self,
        mail: &ArrivedMail,
        mailbox: &Mailbox,
        rules: &CompanyRules,
        is_vouched: bool,
        is_external: bool,
    ) -> Result<(DeliveryPlan, Follow)> {
        let Storage { config, mail: store, .. } = &*self.services.storage;
        let own_rules = store.rules(mailbox.id).await?;
        let preference = store.preference(mailbox.id).await?;
        let senders = config.sender_rules(mailbox.tenant_id, Some(mailbox.id)).await?;
        let labels = if own_rules.is_empty() { Vec::new() } else { store.labels(mailbox.id).await? };
        let forwarding = Forwarding::of(preference.as_ref());
        let wishes = Wishes { rules: &own_rules, senders: &senders, labels: &labels, forwarding: &forwarding };
        let facts = MessageFacts::new(&mail.content, Some(&mail.envelope.sender), is_external);
        let arrival = Arrival {
            facts: &facts,
            sender: &mail.envelope.sender,
            shown_from: mail.content.from_address.as_deref(),
            is_vouched,
            is_spam: mail.is_spam,
        };
        let plan = plan(&arrival, &wishes, rules);
        let reply = Some(AutoReply::of(preference.as_ref())).filter(|reply| reply.is_on && !plan.is_spam);
        let forward_to = plan.forward_to.clone();
        Ok((plan, Follow { forward_to, reply }))
    }

    async fn follow(&self, mail: &ArrivedMail, mailbox: &Arc<Mailbox>, follow: Follow, rules: &CompanyRules) {
        let shown_from = mail.content.from_address.as_deref().filter(|_| mail.envelope.is_vouched() && !mail.is_spam);
        if let Some(sender) = shown_from {
            let MailboxDeliveryServices { storage, collections, clock, .. } = &*self.services;
            let raw = &mail.content.raw;
            let followed = follow_invitation(storage, collections, &**clock, mailbox, raw, sender).await;
            self.warn_when_failed("an answer to an invitation could not be put into a calendar", followed);
        }

        if !follow.forward_to.is_empty() {
            let place = LocalPlace::Mailbox(Arc::clone(mailbox));
            let sent_on = self.send_on(mail, &place, follow.forward_to, mail.envelope.is_vouched()).await;
            self.warn_when_failed("a message could not be forwarded", sent_on);
        }

        if let Some(reply) = follow.reply {
            let sender = &mail.envelope.sender;
            let answered = self.services.replies.answer(mailbox, &reply, &mail.content, sender, rules).await;
            self.warn_when_failed("an automatic reply could not be sent", answered);
        }
    }

    async fn send_on(
        &self,
        mail: &ArrivedMail,
        from: &LocalPlace,
        targets: Vec<String>,
        is_vouched: bool,
    ) -> Result<()> {
        let config = &self.services.storage.config;
        let mut elsewhere = Vec::new();
        for target in targets {
            match config.mailbox_by_address(&target).await? {
                None => elsewhere.push(target),
                Some(mailbox) if mailbox.id == from.id() || mailbox.status != MailboxStatus::Active => {}
                Some(mailbox) => self.store_copy(mail, Arc::new(mailbox), is_vouched).await?,
            }
        }

        self.forward(mail, from, elsewhere).await
    }

    async fn store_copy(&self, mail: &ArrivedMail, mailbox: Arc<Mailbox>, is_vouched: bool) -> Result<()> {
        if !self.has_room_for(&mailbox, mail.content.raw.len() as u64).await? {
            return Ok(());
        }

        let protection = &self.services.protection;
        let rules = protection.rules_of(mailbox.tenant_id).await?;
        let sender = mail.envelope.sender.as_str();
        let verdict = protection.judge_incoming(&rules, &mail.content, sender, is_vouched, &ScanResult::Clean);
        if verdict.refusal.is_some() {
            return Ok(());
        }

        if let Some(because) = &verdict.held {
            return self.hold(mail, &[LocalPlace::Mailbox(mailbox)], because).await;
        }

        let mailbox = &*mailbox;
        let (plan, _) = self.plan_for(mail, mailbox, &rules, is_vouched, verdict.is_external).await?;
        let id = ids::new_id_at(mail.received_at);
        let copy = new_message(mail, id, mailbox, &plan, plan.destination);
        let result = match self.services.writer.add(vec![copy]).await?.pop() {
            Some(result @ MailStoreResult::Stored(_)) => result,
            _ => self.add_to_inbox(mail, id, mailbox, &plan).await?,
        };
        if let MailStoreResult::Stored(stored) = result {
            self.services.quotas.note_growth(&[(mailbox, stored.size)]).await;
            if !plan.is_spam {
                self.announce(mailbox, &stored).await;
            }
        }

        Ok(())
    }

    async fn forward(&self, mail: &ArrivedMail, from: &LocalPlace, mut targets: Vec<String>) -> Result<()> {
        targets.sort_unstable();
        targets.dedup();
        if targets.is_empty() {
            return Ok(());
        }

        let to_draft = |targets: &[String]| InboundMessageDraft {
            action_kind: InboundActionKind::Forward,
            note: Some(super::mail_content::json_of(&targets)),
            ..self.draft(mail, from)
        };
        let drafts = targets.chunks(MOST_FORWARD_TARGETS).map(to_draft).collect();
        self.services.storage.inbound.accept(drafts).await?;
        (self.services.wake_actions)();
        Ok(())
    }

    async fn hold(&self, mail: &ArrivedMail, places: &[LocalPlace], because: &HeldBecause) -> Result<()> {
        let to_draft = |place: &LocalPlace| {
            let note = HeldNote { because: because.clone(), held_for: place.held_for(), is_spam: mail.is_spam };
            InboundMessageDraft {
                route_id: Some(place.id()),
                action_kind: InboundActionKind::Quarantine,
                note: Some(note.to_json()),
                ..self.draft(mail, place)
            }
        };
        let drafts: Vec<InboundMessageDraft> = places.iter().map(to_draft).collect();
        metrics::HELD.add_for(&[because.reason.name()], drafts.len() as u64);
        Ok(self.services.storage.inbound.accept(drafts).await?)
    }

    fn draft(&self, mail: &ArrivedMail, place: &LocalPlace) -> InboundMessageDraft {
        let envelope = &mail.envelope;
        InboundMessageDraft {
            id: ids::new_id_at(mail.received_at),
            tenant_id: place.tenant_id(),
            domain_id: place.domain_id(),
            domain: place.address().rsplit('@').next().unwrap_or_default().to_owned(),
            received_at: mail.received_at,
            remote_address: envelope.remote_address.clone(),
            helo: envelope.helo.clone(),
            tls_used: envelope.tls_used,
            envelope_from: envelope.sender.clone(),
            envelope_to: place.address().to_owned(),
            subject: mail.content.subject.clone(),
            auth: envelope.auth.clone(),
            disposition: InboundDmarcDisposition::None,
            route_id: None,
            action_kind: InboundActionKind::Store,
            note: None,
            raw: mail.content.raw.clone(),
        }
    }

    pub async fn deliver_notice(&self, mailbox: &Mailbox, notice: NewMailMessage) -> Result<bool> {
        let results = self.services.writer.add(vec![notice]).await?;
        let Some(MailStoreResult::Stored(stored)) = results.into_iter().next() else {
            return Ok(false);
        };
        self.announce(mailbox, &stored).await;
        self.services.quotas.note_growth(&[(mailbox, stored.size)]).await;
        Ok(true)
    }

    pub fn announce_again(&self, mailbox: &Mailbox, message: &MailMessage) {
        self.services.push.announce(mailbox.id, &mailbox.address, message);
    }

    async fn announce(&self, mailbox: &Mailbox, stored: &MailMessage) {
        self.services.push.announce(mailbox.id, &mailbox.address, stored);
        if !self.services.platform.is_enabled() {
            return;
        }

        let raised = self.raise_received(mailbox, stored).await;
        self.warn_when_failed("the platform could not be told about new mail in a mailbox", raised);
    }

    async fn raise_received(&self, mailbox: &Mailbox, stored: &MailMessage) -> Result<()> {
        let storage = &self.services.storage;
        let mut users = Vec::new();
        for member in storage.config.mailbox_members(mailbox.id).await? {
            if let Some(user) = storage.config.dashboard_user(member.user_id).await? {
                users.push(NotifiedUser { id: user.id, external_id: user.external_id });
            }
        }

        let folders = storage.mail.folders(mailbox.id).await?;
        let inbox = folders.iter().find(|folder| folder.role == MailFolderRole::Inbox);
        let mail = ReceivedMail {
            message_id: stored.id,
            users: &users,
            from_name: stored.from_name.as_deref(),
            from_address: stored.from_address.as_deref().unwrap_or_default(),
            subject: stored.subject.as_deref().unwrap_or_default(),
            snippet: &stored.snippet,
            unseen: inbox.map_or(0, |inbox| inbox.unseen_count),
        };
        let draft = |tenant: &Tenant, at| events::mailbox_message_received(tenant, mailbox, &mail, at);
        self.services.platform.raise(mailbox.tenant_id, draft).await;
        Ok(())
    }

    fn note(&self, message: &str) {
        self.services.log.write(LogLevel::Information, LOG_SOURCE, message, None);
    }

    fn warn_when_failed<T>(&self, message: &str, result: Result<T>) {
        if let Err(error) = result {
            self.services.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
        }
    }
}

fn mailbox_in(place: &LocalPlace) -> Option<Arc<Mailbox>> {
    if let LocalPlace::Mailbox(mailbox) = place { Some(Arc::clone(mailbox)) } else { None }
}

fn group_in(place: &LocalPlace) -> Option<Arc<MailGroup>> {
    if let LocalPlace::Group(group) = place { Some(Arc::clone(group)) } else { None }
}

fn new_message(
    mail: &ArrivedMail,
    id: Uuid,
    mailbox: &Mailbox,
    plan: &DeliveryPlan,
    destination: MailDestination,
) -> NewMailMessage {
    let placement =
        Placement { destination, kind: MailMessageKind::Received, flags: plan.flags, received_at: mail.received_at };
    NewMailMessage {
        verdict_json: mail.verdict_json.clone(),
        keywords: plan.keywords.clone(),
        ..mail.content.for_mailbox(id, mailbox, placement)
    }
}

fn may_write(
    group: &MailGroup,
    members: &[MailGroupMember],
    writer: &str,
    is_vouched: bool,
    rules: &CompanyRules,
) -> bool {
    match group.who_may_write {
        GroupWriters::Everyone => true,
        GroupWriters::Company => is_vouched && rules.is_own_domain(writer),
        GroupWriters::Members => is_vouched && members.iter().any(|member| member.address == writer),
    }
}

fn list_id_of(group: &MailGroup) -> String {
    format!("<{}>", group.address.replacen('@', ".", 1))
}

fn carries_list_id(raw: &[u8], list_id: &str) -> bool {
    HeaderList::parse(raw).iter().any(|header| header.name_is("X-EggMail-Group") && header.value().trim() == list_id)
}

fn with_list_headers(raw: &Bytes, group: &MailGroup, list_id: &str) -> Result<Bytes> {
    let failed =
        |error: eggmail_mime::MimeError| ServerError::new("the headers of a group could not be added").caused_by(error);
    let mut editor = MessageHeaderEditor::new(raw);
    editor.remove("List-Id").and_then(|editor| editor.remove("List-Post")).map_err(ServerError::of)?;
    editor.prepend("List-Post", &format!("<mailto:{}>", group.address), true).map_err(failed)?;
    editor.prepend("List-Id", list_id, true).map_err(failed)?;
    editor.prepend("X-EggMail-Group", list_id, true).map_err(failed)?;
    Ok(editor.to_bytes().into())
}
