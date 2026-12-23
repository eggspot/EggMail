pub mod attachment_choice;

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::clock::Clock;
use eggmail_core::message_trace::{MessageTracer, SUBMIT_SPAN, Span, SpanKind};
use eggmail_core::{EmailAddress, ids};
use eggmail_mime::builder::generate_message_id;
use eggmail_mime::{
    AddressList, CommonDomain, ExtractedContent, HeaderId, HeaderList, MessageHeaderEditor, MimeAnomalies, MimeError,
    MimeMessage, date, header_names, inspection,
};
use eggmail_policy::{SenderPolicy, SenderRejection};
use eggmail_storage::records::{
    AcceptedMessage, AcceptedRecipient, AttachmentInfo, Domain, IdempotencyKey, IntakeResult, MessageContent,
    MessageSource, Tenant,
};
use eggmail_storage::{Storage, StorageError};
use uuid::Uuid;

use crate::api::mail::draft_state;
use crate::change_signal::ChangeSignal;
use crate::error::ServerError;
use crate::tenant_cache::TenantCache;
use attachment_choice::AttachmentChoice;

const HEADERS_NAMING_HIDDEN_RECIPIENTS: [&str; 3] = [header_names::BCC, "Resent-Bcc", draft_state::HEADER];
const BYTES_PER_MEBIBYTE: usize = 1024 * 1024;

#[derive(Debug, Clone)]
pub struct SubmissionOptions {
    pub message_id_domain: String,
    pub max_message_bytes: usize,
    pub policy: SenderPolicy,
    pub cache_lifetime: Duration,
}

impl SubmissionOptions {
    pub fn new(message_id_domain: impl Into<String>, policy: SenderPolicy) -> Self {
        Self {
            message_id_domain: message_id_domain.into(),
            max_message_bytes: 25 * BYTES_PER_MEBIBYTE,
            policy,
            cache_lifetime: Duration::from_secs(5),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Submission<'a> {
    pub message_id: Option<Uuid>,
    pub tenant: &'a Tenant,
    pub source: MessageSource,
    pub envelope_from: EmailAddress,
    pub recipients: Vec<EmailAddress>,
    pub message: Bytes,
    pub received_header: &'a [u8],
    pub remote_address: Option<String>,
    pub authenticated: Option<String>,
    pub idempotency: Option<IdempotencyKey>,
    pub store_attachments: Option<bool>,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmissionRefusal {
    MessageTooLarge,
    Malformed(&'static str),
    TooManyRecipients(SenderRejection),
    NotAllowed(SenderRejection),
}

impl SubmissionRefusal {
    pub fn detail(&self) -> &str {
        match self {
            Self::MessageTooLarge => "message exceeds the size limit",
            Self::Malformed(problem) => problem,
            Self::TooManyRecipients(_) => "too many recipients",
            Self::NotAllowed(rejection) => &rejection.message,
        }
    }

    pub fn rejection(&self) -> Option<&SenderRejection> {
        match self {
            Self::TooManyRecipients(rejection) | Self::NotAllowed(rejection) => Some(rejection),
            Self::MessageTooLarge | Self::Malformed(_) => None,
        }
    }
}

#[derive(Debug)]
pub enum SubmissionError {
    Refused(SubmissionRefusal),
    Failed(ServerError),
}

impl From<SubmissionRefusal> for SubmissionError {
    fn from(refusal: SubmissionRefusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<StorageError> for SubmissionError {
    fn from(error: StorageError) -> Self {
        Self::Failed(error.into())
    }
}

impl From<MimeError> for SubmissionError {
    fn from(error: MimeError) -> Self {
        Self::Failed(ServerError::new("the headers of the message could not be completed").caused_by(error))
    }
}

pub struct Submitter {
    storage: Arc<Storage>,
    clock: Arc<dyn Clock>,
    tracer: MessageTracer,
    options: SubmissionOptions,
    domains: TenantCache<Arc<[Domain]>>,
    attachment_choice: AttachmentChoice,
}

struct Prepared {
    message: AcceptedMessage,
    may_keep_attachments: bool,
}

struct SendingDomain {
    id: Uuid,
    name: String,
}

impl Submitter {
    pub fn new(
        storage: Arc<Storage>,
        clock: Arc<dyn Clock>,
        tracer: MessageTracer,
        domain_changes: Arc<ChangeSignal>,
        content_setting_changes: Arc<ChangeSignal>,
        options: SubmissionOptions,
    ) -> Self {
        let domains = TenantCache::new(options.cache_lifetime, Arc::clone(&clock), domain_changes);
        let content_settings = TenantCache::new(options.cache_lifetime, Arc::clone(&clock), content_setting_changes);
        let store_by_default = storage.options().content.store_attachments;
        let attachment_choice = AttachmentChoice::new(storage.config.clone(), content_settings, store_by_default);
        Self { storage, clock, tracer, options, domains, attachment_choice }
    }

    pub async fn submit(&self, submission: Submission<'_>) -> Result<IntakeResult, SubmissionError> {
        if submission.message.len() + submission.received_header.len() > self.options.max_message_bytes {
            return Err(SubmissionRefusal::MessageTooLarge.into());
        }

        let (tenant, requested) = (submission.tenant, submission.store_attachments);
        let domains = self.domains_of(tenant.id).await?;
        let Prepared { mut message, may_keep_attachments } = self.prepare(submission, &domains)?;
        if may_keep_attachments {
            message.retain_raw = match requested {
                Some(requested) => requested,
                None => self.attachment_choice.of(tenant).await?,
            };
        }

        let mut span = self.start_span(&message);
        let result = self.storage.queue.accept(message).await?;
        if let Some(span) = &mut span {
            describe_outcome(span, &result);
        }

        Ok(result)
    }

    pub async fn domains_of(&self, tenant_id: Uuid) -> Result<Arc<[Domain]>, StorageError> {
        let load = async { self.storage.config.domains(Some(tenant_id)).await.map(Arc::from) };
        self.domains.get_or_load(tenant_id, load).await
    }

    fn prepare(&self, submission: Submission<'_>, domains: &[Domain]) -> Result<Prepared, SubmissionError> {
        let recipients = distinct(submission.recipients);
        if recipients.is_empty() {
            return Err(SubmissionRefusal::Malformed("no recipients").into());
        }

        self.options.policy.check_recipient_count(recipients.len()).map_err(SubmissionRefusal::TooManyRecipients)?;
        let parsed = MimeMessage::parse(&submission.message);
        let from_domain = header_from_domain(&parsed).map_err(SubmissionRefusal::Malformed)?;
        let approved = self
            .options
            .policy
            .approve(submission.tenant, &submission.envelope_from, Some(&from_domain), domains)
            .map_err(SubmissionRefusal::NotAllowed)?;
        let sending_domain = SendingDomain { id: approved.domain.id, name: approved.domain.name.clone() };

        let now = self.clock.now();
        let (raw, message_id_header) =
            self.complete_headers(&parsed, &submission.message, submission.received_header)?;
        let is_private = matches!(submission.source, MessageSource::Mailbox | MessageSource::Gateway);
        let content = if is_private { None } else { self.content_of(&parsed) };
        let options = self.storage.options();
        let has_attachments = content.as_ref().is_some_and(|content| !content.attachments.is_empty());
        let to_delivery = |address| AcceptedRecipient { delivery_id: ids::new_id_at(now), address };
        let message = AcceptedMessage {
            message_id: submission.message_id.unwrap_or_else(|| ids::new_id_at(now)),
            tenant_id: submission.tenant.id,
            source: submission.source,
            envelope_from: submission.envelope_from,
            recipients: recipients.into_iter().map(to_delivery).collect(),
            headers_utf8: inspection::has_valid_utf8_headers(&raw),
            raw: Bytes::from(raw),
            received_at: now,
            expires_at: now + options.queue.max_lifetime,
            idempotency: submission.idempotency,
            remote_address: submission.remote_address,
            authenticated: submission.authenticated,
            content,
            retain_raw: false,
            sending_domain: Some(sending_domain.name),
            sending_domain_id: Some(sending_domain.id),
            message_id_header: Some(message_id_header),
            tags: distinct(submission.tags),
        };
        Ok(Prepared { message, may_keep_attachments: has_attachments && options.content.allow_attachment_storage })
    }

    fn complete_headers(
        &self,
        parsed: &MimeMessage<'_>,
        message: &[u8],
        received_header: &[u8],
    ) -> Result<(Vec<u8>, String), MimeError> {
        let headers = parsed.headers();
        let mut editor = MessageHeaderEditor::new(message);
        for name in HEADERS_NAMING_HIDDEN_RECIPIENTS {
            if headers.first_named(name).is_some() {
                editor.remove(name)?;
            }
        }

        let message_id = match headers.first(HeaderId::MessageId) {
            Some(existing) => existing.value().into_owned(),
            None => {
                let created = generate_message_id(&self.options.message_id_domain, self.clock.as_ref())?;
                editor.prepend(header_names::MESSAGE_ID, &created, false)?;
                created
            }
        };
        if !headers.contains(HeaderId::Date) {
            editor.prepend(header_names::DATE, &date::format(self.clock.now()), false)?;
        }

        if !received_header.is_empty() {
            editor.prepend_raw(received_header)?;
        }

        Ok((editor.to_bytes(), message_id))
    }

    fn content_of(&self, parsed: &MimeMessage<'_>) -> Option<MessageContent> {
        let options = self.storage.options();
        if !options.records_history() || !options.content.retain {
            return None;
        }

        let extracted = ExtractedContent::extract(parsed, options.content.max_stored_body_bytes);
        let truncated = extracted.is_truncated();
        let attachments = extracted.attachments.into_iter().map(|attachment| AttachmentInfo {
            file_name: attachment.file_name,
            content_type: Some(attachment.content_type),
            size: attachment.size as u64,
            content_id: attachment.content_id,
        });
        Some(MessageContent {
            subject: extracted.subject.filter(|_| options.content.store_subject),
            text: extracted.text_body.map(Cow::into_owned),
            html: extracted.html_body.map(Cow::into_owned),
            attachments: attachments.collect(),
            truncated,
        })
    }

    fn start_span(&self, message: &AcceptedMessage) -> Option<Span> {
        let mut span = self.tracer.start(SUBMIT_SPAN, message.message_id, SpanKind::Internal)?;
        span.set_tag("mta.tenant.id", ids::compact(message.tenant_id));
        span.set_tag("mta.message.source", message.source.name());
        span.set_tag("mta.message.recipients", message.recipients.len() as i64);
        span.set_tag("mta.message.size", message.raw.len() as i64);
        Some(span)
    }
}

fn describe_outcome(span: &mut Span, result: &IntakeResult) {
    match result {
        IntakeResult::Accepted(_) => span.set_tag("mta.submit.outcome", "accepted"),
        IntakeResult::DuplicateIdempotencyKey { message_id, .. } => {
            span.set_tag("mta.submit.outcome", "duplicate");
            span.set_tag("mta.submit.original_message_id", ids::compact(*message_id));
        }
    }
}

fn lists_every_header(headers: &HeaderList<'_>) -> bool {
    !headers.anomalies().has_any(MimeAnomalies::TOO_MANY_HEADERS | MimeAnomalies::HEADER_BLOCK_TOO_LARGE)
}

fn header_from_domain(message: &MimeMessage<'_>) -> Result<String, &'static str> {
    let headers = message.headers();
    if !lists_every_header(headers) {
        return Err("the message has too many headers");
    }

    let from = headers.first(HeaderId::From).ok_or("message has no From header")?;
    if headers.all(HeaderId::From).count() > 1 {
        return Err("the message has more than one From header");
    }

    let limits = message.limits();
    let addresses = AddressList::parse_with(&from.value_up_to(limits.max_header_value_bytes), limits);
    match addresses.common_domain() {
        CommonDomain::Single(domain) => Ok(domain),
        CommonDomain::Multiple(_) => Err("the From header must use a single domain"),
        CommonDomain::NoValidMailbox => Err("the From header has no valid address"),
    }
}

pub(crate) fn distinct<T: Clone + Eq + std::hash::Hash>(values: Vec<T>) -> Vec<T> {
    let mut seen = HashSet::with_capacity(values.len());
    values.into_iter().filter(|value| seen.insert(value.clone())).collect()
}
