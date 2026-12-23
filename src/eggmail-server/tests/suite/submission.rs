use std::collections::HashSet;
use std::time::Duration;

use eggmail_core::EmailAddress;
use eggmail_mime::{ExtractedContent, MimeMessage};
use eggmail_server::submission::{Submission, SubmissionError, SubmissionOptions, SubmissionRefusal, Submitter};
use eggmail_storage::records::{DomainStatus, IdempotencyKey, IntakeResult, Tenant};
use uuid::Uuid;

use crate::intake_rig::{RECEIVED, accepted, address, crlf, submission, submission_options, submitter, submitter_with};
use crate::stores::{START, TestStore, only, together};

const PLAIN: &str = "From: Acme <news@example.org>\nTo: rcpt@dest.example\nSubject: Hello\n\
    Date: Mon, 12 Oct 2026 08:00:00 +0000\nMessage-ID: <given@example.org>\nMIME-Version: 1.0\n\
    Content-Type: text/plain; charset=utf-8\n\nbody text\n";
const LATE_FIELDS: &str = "Subject: s\nDate: Mon, 12 Oct 2026 08:00:00 +0000\nMessage-ID: <m@example.org>\n";
const RECIPIENT: [&str; 1] = ["rcpt@dest.example"];

struct Sending {
    store: TestStore,
    tenant: Tenant,
    submitter: Submitter,
}

impl Sending {
    async fn new(store: TestStore) -> Self {
        Self::with_options(store, submission_options()).await
    }

    async fn with_options(store: TestStore, options: SubmissionOptions) -> Self {
        let tenant = store.add_sending_tenant("Acme", "example.org").await;
        let (submitter, _) = submitter_with(&store, options);
        Self { store, tenant, submitter }
    }

    async fn submit(&self, message: impl Into<Vec<u8>>) -> Result<IntakeResult, SubmissionError> {
        self.submit_to(message, &RECIPIENT).await
    }

    async fn submit_to(
        &self,
        message: impl Into<Vec<u8>>,
        recipients: &[impl AsRef<str>],
    ) -> Result<IntakeResult, SubmissionError> {
        self.submitter.submit(submission(&self.tenant, message, recipients)).await
    }

    async fn stored_after(&self, message: &str) -> String {
        let id = accepted(self.submit(crlf(message)).await);
        self.store.queued_message(id).await
    }

    async fn queued_for(&self, recipients: &[impl AsRef<str>]) -> Vec<String> {
        accepted(self.submit_to(crlf(PLAIN), recipients).await);
        let deliveries = self.store.claim_deliveries().await;
        let mut recipients: Vec<_> = deliveries.iter().map(|queued| queued.recipient.to_string()).collect();
        recipients.sort();
        recipients
    }
}

fn refusal_of(result: Result<IntakeResult, SubmissionError>) -> SubmissionRefusal {
    match result {
        Err(SubmissionError::Refused(refusal)) => refusal,
        other => panic!("a refusal is expected: {other:?}"),
    }
}

on_both_stores! {
    async fn a_complete_message_only_gains_the_received_field(store) {
        let sending = Sending::new(store).await;
        let raw = sending.stored_after(PLAIN).await;
        assert_eq!(raw, format!("{RECEIVED}{}", PLAIN.replace('\n', "\r\n")));
        let delivery = only(sending.store.claim_deliveries().await);
        assert_eq!(delivery.sending_domain.as_deref(), Some("example.org"));
    }

    async fn a_missing_message_id_and_date_go_between_received_and_the_fields_of_the_client(store) {
        let sending = Sending::new(store).await;
        let raw = sending.stored_after("From: news@example.org\nTo: rcpt@dest.example\nSubject: Hello\n\nbody\n").await;
        let lines: Vec<&str> = raw.split("\r\n").collect();
        assert!(lines[0].starts_with("Received: from client.test"), "{raw}");
        assert!(lines[3].starts_with("Date: "), "{raw}");
        assert!(lines[4].starts_with("Message-ID: <") && lines[4].ends_with("@egg.test>"), "{raw}");
        assert_eq!(lines[5], "From: news@example.org");
    }

    async fn bcc_is_removed_whatever_its_case_or_spacing(store) {
        let sending = Sending::new(store).await;
        let fields = [
            "Bcc: hidden@dest.example",
            "BCC: hidden@dest.example",
            "bcc : hidden@dest.example",
            "Bcc: hidden@dest.example,\n hidden2@dest.example",
        ];
        for field in fields {
            let head = format!("From: news@example.org\nTo: rcpt@dest.example\nX-Bccish: keep\n{field}\n");
            let raw = sending.stored_after(&format!("{head}{LATE_FIELDS}\nbody\n")).await;
            assert!(!raw.contains("hidden"), "{field}: {raw}");
            assert_eq!(raw.to_lowercase().matches("bcc").count(), 1, "{field}: {raw}");
            assert!(raw.contains("X-Bccish: keep\r\n"), "{field}: {raw}");
        }
    }

    async fn a_draft_of_the_webmail_sent_by_another_program_keeps_its_hidden_recipients_hidden(store) {
        let sending = Sending::new(store).await;
        let head = format!("From: news@example.org\nTo: rcpt@dest.example\n{LATE_FIELDS}");
        let draft = format!("{head}X-EggMail-Draft: aGlk ZGVu\nResent-Bcc: b@c.example\n\nbody\n");
        let raw = sending.stored_after(&draft).await;
        assert!(!raw.contains("X-EggMail-Draft") && !raw.contains("aGlk") && !raw.contains("Resent-Bcc"), "{raw}");
        assert!(raw.ends_with("body\r\n"), "{raw}");
    }

    async fn the_history_shows_what_the_stored_message_contains(store) {
        let sending = Sending::new(store).await;
        let message = "From: =?utf-8?Q?Ren=C3=A9e?= <news@example.org>\nTo: rcpt@dest.example\n\
            Subject: =?utf-8?Q?Caf=C3=A9?= party\nMIME-Version: 1.0\n\
            Content-Type: multipart/mixed; boundary=\"b\"\n\n\
            --b\nContent-Type: text/plain; charset=utf-8\n\nplain text\n\
            --b\nContent-Type: text/html\n\n<p>html</p>\n\
            --b\nContent-Type: application/pdf; name=\"report.pdf\"\n\
            Content-Disposition: attachment; filename=\"report.pdf\"\n\
            Content-Transfer-Encoding: base64\n\nQUJDREVGRw==\n--b--\n";
        let id = accepted(sending.submit(crlf(message)).await);
        let raw = sending.store.queued_message(id).await;
        let content = sending.store.recorded_content(&sending.tenant, id).await;
        let extracted = ExtractedContent::extract(&MimeMessage::parse(raw.as_bytes()), 262_144);
        assert_eq!(content.subject.as_deref(), Some("Café party"));
        assert_eq!(content.text.as_deref(), extracted.text_body.as_deref());
        assert_eq!(content.html.as_deref(), extracted.html_body.as_deref());
        assert_eq!((content.text.as_deref(), content.html.as_deref()), (Some("plain text"), Some("<p>html</p>")));
        let attachment = only(content.attachments);
        assert_eq!(attachment.file_name.as_deref(), Some("report.pdf"));
        assert_eq!((attachment.content_type.as_deref(), attachment.size), (Some("application/pdf"), 7));
    }

    async fn the_history_keeps_every_body_as_text_whatever_its_encoding(store) {
        let sending = Sending::new(store).await;
        let messages = [
            "Content-Type: text/plain; charset=utf-8\n\nCafé € 😀\n",
            "\nplain, no content type\nsecond line\n",
            "Content-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: base64\n\nQ2Fmw6kK\n",
            "MIME-Version: 1.0\nContent-Type: multipart/alternative; boundary=\"b\"\n\n\
             --b\nContent-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: 8bit\n\ntéxt\n\
             --b\nContent-Type: text/html; charset=utf-8\n\n<p>hé</p>\n--b--\n",
            "Content-Type: text/plain; charset=utf-8\n\n\n",
        ];
        let head = "From: news@example.org\nSubject: s\n";
        let mut inputs: Vec<Vec<u8>> = Vec::new();
        for message in messages {
            let message = format!("{head}{message}");
            inputs.push(crlf(&message));
            inputs.push(message.into_bytes());
        }

        let mut latin = crlf(&format!("{head}Content-Type: text/plain; charset=iso-8859-1\n\n"));
        latin.extend_from_slice(b"caf\xE9\r\n");
        inputs.push(latin);
        for input in inputs {
            let shown = String::from_utf8_lossy(&input).into_owned();
            let parsed = MimeMessage::parse(&input);
            let expected = ExtractedContent::extract(&parsed, 262_144);
            let id = accepted(sending.submit(input.clone()).await);
            let content = sending.store.recorded_content(&sending.tenant, id).await;
            assert_eq!(content.text.as_deref(), expected.text_body.as_deref(), "{shown}");
            assert_eq!(content.html.as_deref(), expected.html_body.as_deref(), "{shown}");
        }

        let id = accepted(sending.submit(crlf(&format!("{head}{}", messages[0]))).await);
        let content = sending.store.recorded_content(&sending.tenant, id).await;
        assert_eq!(content.text.as_deref(), Some("Café € 😀\r\n"));
    }

    async fn the_sending_domain_comes_from_the_from_header(store) {
        let sending = Sending::new(store).await;
        let fields = [
            "From: news@example.org",
            "From: News <NEWS@EXAMPLE.ORG>",
            "From: \"Doe, Jane\" <jane@example.org>",
            "From: =?utf-8?Q?Caf=C3=A9?= <news@example.org>",
            "From: Display Name Long Enough To Fold\n <news@example.org>",
            "From: news@mail.example.org",
            "From: a@example.org, b@Example.Org",
        ];
        for field in fields {
            accepted(sending.submit(crlf(&format!("{field}\nTo: rcpt@dest.example\n{LATE_FIELDS}\nbody\n"))).await);
            let delivery = only(sending.store.claim_deliveries().await);
            assert_eq!(delivery.sending_domain.as_deref(), Some("example.org"), "{field}");
        }
    }

    async fn a_from_header_that_names_no_single_domain_is_refused(store) {
        let sending = Sending::new(store).await;
        let cases = [
            ("To: rcpt@dest.example", "message has no From header"),
            ("From: nobody", "the From header has no valid address"),
            ("From: ", "the From header has no valid address"),
            ("From: a@example.org, b@other.example", "the From header must use a single domain"),
            ("From: Group: a@example.org, b@other.example;", "the From header must use a single domain"),
            ("From: a@example.org\nFrom: b@other.example", "the message has more than one From header"),
            ("From: a@example.org\nTo: b@d.example\nfrom : c@d.example", "the message has more than one From header"),
        ];
        for (field, detail) in cases {
            let refusal = refusal_of(sending.submit(crlf(&format!("{field}\nSubject: s\n\nbody\n"))).await);
            assert_eq!(refusal, SubmissionRefusal::Malformed(detail), "{field}");
            assert_eq!(refusal.detail(), detail);
        }

        assert_eq!(sending.store.queue.statistics().await.expect("the queue is readable").queued, 0);
    }

    async fn a_header_hidden_behind_too_many_others_is_refused(store) {
        let sending = Sending::new(store).await;
        for hiding in ["X-Filler: x\n".repeat(1000), format!("X-Filler: {}\n", "x\n ".repeat(100_000))] {
            let message = format!("From: a@example.org\n{hiding}From: b@other.example\nBcc: c@dest.example\n\nbody\n");
            let refusal = refusal_of(sending.submit(crlf(&message)).await);
            assert_eq!(refusal, SubmissionRefusal::Malformed("the message has too many headers"));
        }
    }

    async fn a_domain_of_somebody_else_is_refused_by_the_sender_policy(store) {
        let sending = Sending::new(store).await;
        sending.store.add_sending_tenant("Globex", "other.example").await;
        let refusal = refusal_of(sending.submit(crlf("From: news@other.example\nSubject: s\n\nbody\n")).await);
        assert!(matches!(refusal, SubmissionRefusal::NotAllowed(_)), "{refusal:?}");
        let rejection = refusal.rejection().expect("a rejection of the policy");
        assert_eq!((rejection.code, rejection.smtp_code), ("sender_domain_not_registered", 550));
    }

    async fn a_recipient_that_is_named_twice_gets_the_message_once(store) {
        let sending = Sending::new(store).await;
        let named = ["b@dest.example", "a@dest.example", "b@dest.example", "c@dest.example", "a@dest.example"];
        assert_eq!(sending.queued_for(&named).await, ["a@dest.example", "b@dest.example", "c@dest.example"]);
        let many: Vec<String> = (0..40).map(|number| format!("r{}@dest.example", number % 25)).collect();
        assert_eq!(sending.queued_for(&many).await.len(), 25);
        assert_eq!(sending.queued_for(&["Sam@dest.example", "sam@dest.example"]).await.len(), 2);
    }

    async fn size_and_recipient_limits_are_kept(store) {
        let options = SubmissionOptions { max_message_bytes: 100_000, ..submission_options() };
        let sending = Sending::with_options(store, options).await;
        let too_large = refusal_of(sending.submit(vec![0; 200_000]).await);
        assert_eq!(too_large, SubmissionRefusal::MessageTooLarge);
        let largest = 100_000 - RECEIVED.len();
        assert_ne!(refusal_of(sending.submit(vec![0; largest]).await), SubmissionRefusal::MessageTooLarge);
        assert_eq!(refusal_of(sending.submit(vec![0; largest + 1]).await), SubmissionRefusal::MessageTooLarge);

        let none: [&str; 0] = [];
        assert_eq!(refusal_of(sending.submit_to(crlf(PLAIN), &none).await).detail(), "no recipients");
        let hundred_and_one: Vec<String> = (0..101).map(|number| format!("r{number}@dest.example")).collect();
        let refusal = refusal_of(sending.submit_to(crlf(PLAIN), &hundred_and_one).await);
        assert_eq!(refusal.detail(), "too many recipients");
        assert_eq!(sending.queued_for(&hundred_and_one[1..]).await.len(), 100);
    }

    async fn without_a_cache_every_submission_still_completes(store) {
        let options = SubmissionOptions { cache_lifetime: Duration::ZERO, ..submission_options() };
        let sending = Sending::with_options(store, options).await;
        for number in 0..5 {
            let raw = sending.stored_after(&PLAIN.replace("Hello", &format!("Round {number}"))).await;
            assert!(raw.contains(&format!("Subject: Round {number}\r\n")), "{raw}");
        }
    }

    async fn a_repeated_idempotency_key_returns_the_first_message(store) {
        let sending = Sending::new(store).await;
        let with_key = |message: &str| Submission {
            idempotency: Some(IdempotencyKey {
                key: "order-7".to_owned(),
                fingerprint: Some("f1".to_owned()),
                lifetime: None,
            }),
            ..submission(&sending.tenant, crlf(message), &RECIPIENT)
        };
        let first = accepted(sending.submitter.submit(with_key(PLAIN)).await);
        let again = sending.submitter.submit(with_key(PLAIN)).await.expect("the key is known");
        let expected = IntakeResult::DuplicateIdempotencyKey { message_id: first, fingerprint: Some("f1".to_owned()) };
        assert_eq!(again, expected);
        assert_eq!(sending.store.claim_deliveries().await.len(), 1);
    }

    async fn a_refused_submission_does_not_use_up_its_idempotency_key(store) {
        let sending = Sending::new(store).await;
        let with_key = |message: &str| Submission {
            idempotency: Some(IdempotencyKey { key: "order-8".to_owned(), fingerprint: None, lifetime: None }),
            ..submission(&sending.tenant, crlf(message), &RECIPIENT)
        };
        refusal_of(sending.submitter.submit(with_key("Subject: no sender\n\nbody\n")).await);
        let given_up = tokio::time::timeout(Duration::ZERO, sending.submitter.submit(with_key(PLAIN))).await;
        let result = match given_up {
            Ok(result) => result,
            Err(_) => sending.submitter.submit(with_key(PLAIN)).await,
        };
        let id = result.expect("the message is queued").message_id();
        assert!(sending.store.queued_message(id).await.contains("Subject: Hello"));
    }

    async fn tags_are_kept_once_each_in_their_order(store) {
        let sending = Sending::new(store).await;
        let tags = ["welcome", "welcome", "autumn"].map(str::to_owned).to_vec();
        let tagged = Submission { tags, ..submission(&sending.tenant, crlf(PLAIN), &RECIPIENT) };
        let id = accepted(sending.submitter.submit(tagged).await);
        let detail = sending.store.history.message(sending.tenant.id, id).await.expect("readable").expect("recorded");
        assert_eq!(detail.summary.tags, ["welcome", "autumn"]);
    }

    async fn a_change_of_the_domains_is_seen_at_once(store) {
        let sending = Sending::new(store).await;
        let (submitter, changes) = submitter_with(&sending.store, submission_options());
        let message = crlf("From: news@later.example\nSubject: s\n\nbody\n");
        let from_later = || submission(&sending.tenant, message.clone(), &RECIPIENT);
        refusal_of(submitter.submit(from_later()).await);
        sending.store.add_domain(&sending.tenant, "later.example", DomainStatus::Verified).await;
        refusal_of(submitter.submit(from_later()).await);
        changes.domains.note();
        accepted(submitter.submit(from_later()).await);
    }

    async fn submissions_of_two_tenants_at_once_stay_apart(store) {
        let acme = store.add_sending_tenant("Acme", "a.example").await;
        let globex = store.add_sending_tenant("Globex", "b.example").await;
        let submitter = submitter(&store);
        let sent: Vec<Sent<'_>> = (0..240)
            .map(|number| match number % 2 {
                0 => Sent::new(&acme, &globex, "a.example", number),
                _ => Sent::new(&globex, &acme, "b.example", number),
            })
            .collect();
        let results = together(sent.iter().map(|message| submitter.submit(message.submission()))).await;
        let ids: Vec<Uuid> = results.into_iter().map(accepted).collect();
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), sent.len());

        let deliveries = store.claim_deliveries().await;
        assert_eq!(deliveries.len(), sent.iter().map(|message| message.recipients.len()).sum::<usize>());
        for (message, id) in sent.iter().zip(ids) {
            let raw = store.queued_message(id).await;
            assert!(raw.starts_with(&message.received), "{raw}");
            assert_eq!(raw.matches("Received: ").count(), 1, "{raw}");
            assert!(raw.contains(&format!("Subject: {}\r\n", message.subject)), "{raw}");
            assert!(raw.ends_with(&message.body), "{raw}");
            let mine: Vec<_> = deliveries.iter().filter(|delivery| delivery.message_id == id).collect();
            let mut recipients: Vec<_> = mine.iter().map(|delivery| delivery.recipient.to_string()).collect();
            recipients.sort();
            assert_eq!(recipients, message.recipients);
            for delivery in mine {
                assert_eq!(delivery.tenant_id, message.tenant.id);
                assert_eq!(delivery.envelope_from, message.sender);
                assert_eq!(delivery.sending_domain.as_deref(), Some(message.sender.domain()));
            }

            let content = store.recorded_content(message.tenant, id).await;
            assert_eq!(content.subject.as_deref(), Some(message.subject.as_str()));
            assert_eq!(content.text.as_deref(), Some(message.body.as_str()));
            let seen_by_the_other = store.history.message(message.stranger.id, id).await;
            assert!(seen_by_the_other.expect("the history is readable").is_none());
        }
    }

    async fn a_storage_failure_is_not_a_refusal(store) {
        let sending = Sending::new(store).await;
        accepted(sending.submit(crlf(PLAIN)).await);
        sending.store.storage.close().await;
        let failure = sending.submit(crlf(PLAIN)).await;
        assert!(matches!(failure, Err(SubmissionError::Failed(_))), "{failure:?}");
    }
}

struct Sent<'a> {
    tenant: &'a Tenant,
    stranger: &'a Tenant,
    sender: EmailAddress,
    received: String,
    subject: String,
    body: String,
    recipients: Vec<String>,
}

impl<'a> Sent<'a> {
    fn new(tenant: &'a Tenant, stranger: &'a Tenant, domain: &str, number: usize) -> Self {
        let recipient = |index| format!("rcpt{number}-{index}@dest{}.example", number % 5);
        Self {
            tenant,
            stranger,
            sender: address(&format!("sender@{domain}")),
            received: format!("Received: from client.test\r\n\tby egg.test with ESMTPA id m{number};\r\n\t{START}\r\n"),
            subject: format!("Subject m{number}"),
            body: format!("Body of m{number} café {}\r\n", "x".repeat(number)),
            recipients: (0..=number % 3).map(recipient).collect(),
        }
    }

    fn submission(&self) -> Submission<'_> {
        let message = format!(
            "From: {}\r\nTo: {}\r\nSubject: {}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{}",
            self.sender,
            self.recipients.join(", "),
            self.subject,
            self.body
        );
        Submission {
            envelope_from: self.sender.clone(),
            received_header: self.received.as_bytes(),
            ..submission(self.tenant, message, &self.recipients)
        }
    }
}
