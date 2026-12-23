use std::env;
use std::sync::Arc;

use bytes::Bytes;
use eggmail_core::ids;
use eggmail_server::mailboxes::mail_content::{MailContent, Placement};
use eggmail_storage::Storage;
use eggmail_storage::options::SqliteSyncMode;
use eggmail_storage::records::{
    MailDestination, MailFlags, MailFolderRole, MailMessage, MailMessageKind, MailQuery, MailStoreResult, MailUids,
    MailUpdate, Mailbox, MailboxStatus, NewMailMessage,
};
use eggmail_testkit::Random;
use time::{Duration, OffsetDateTime};
use tokio::task::JoinSet;
use uuid::{Uuid, uuid};

use crate::Result;
use crate::measure::Bench;
use crate::pipeline::POSTGRES_VARIABLE;
use crate::steps::queue::{finish, open_postgres, open_sqlite};

const TENANT: Uuid = uuid!("a0000000-0000-7000-8000-000000000001");
const WRITERS: usize = 8;
const DELIVERED_IN_A_BATCH: usize = 256;
const MESSAGES_IN_THE_LARGE_MAILBOX: usize = 100_000;
const STORED_IN_A_BATCH: usize = 500;
const MESSAGES_IN_A_THREAD: usize = 4;
const SENDERS: usize = 500;
const WORDS: usize = 5_000;
const WORDS_IN_A_MESSAGE: usize = 60;
const COMMON_WORD: &str = "invoice";
const MESSAGES_WITH_THE_COMMON_WORD: usize = 5;
const RARE_WORD: &str = "albatross";
const MESSAGES_WITH_THE_RARE_WORD: usize = 10_000;
const PAGE: usize = 50;
const CHANGES_SINCE_THE_LAST_SYNC: i64 = 20;

struct LargeMailbox {
    storage: Arc<Storage>,
    mailbox: Mailbox,
    inbox: Uuid,
    newest: MailMessage,
    change_sequence: i64,
}

struct LetterWriter {
    random: Random,
    words: Vec<String>,
    start: OffsetDateTime,
}

pub(super) async fn run(bench: &mut Bench) -> Result<()> {
    let directory = tempfile::tempdir()?;
    let storage = open_sqlite(directory.path(), SqliteSyncMode::Off).await?;
    measure(bench, &storage, "SQLite, sync off").await?;
    storage.close().await;

    let Ok(connection_string) = env::var(POSTGRES_VARIABLE) else {
        eprintln!("Mailboxes on PostgreSQL are not measured: {POSTGRES_VARIABLE} is not set");
        return Ok(());
    };
    let storage = open_postgres(&connection_string, WRITERS + 2).await?;
    measure(bench, &storage, "PostgreSQL").await?;
    storage.close().await;
    Ok(())
}

async fn measure(bench: &mut Bench, storage: &Arc<Storage>, backend: &str) -> Result<()> {
    let mut letters = LetterWriter::new();
    let letter = letters.write(0);
    let mut mailboxes = Vec::with_capacity(WRITERS);
    for number in 0..WRITERS {
        mailboxes.push(open_mailbox(storage, &format!("person{number}@bench.test")).await?);
    }

    let name = format!("mailbox: deliver to {WRITERS} mailboxes, {backend}");
    bench.measure_batches(&name, DELIVERED_IN_A_BATCH, async || deliver(storage, &mailboxes, &letter).await).await;

    let large = LargeMailbox::fill(bench, storage, &mut letters, backend).await?;
    large.measure_reading(bench, backend).await;
    large.measure_changes(bench, backend).await;
    Ok(())
}

async fn open_mailbox(storage: &Storage, address: &str) -> Result<Mailbox> {
    let now = OffsetDateTime::now_utc();
    let mailbox = Mailbox {
        id: ids::new_id(),
        tenant_id: TENANT,
        domain_id: Uuid::nil(),
        address: address.to_owned(),
        display_name: String::new(),
        status: MailboxStatus::Active,
        quota_bytes: None,
        daily_send_limit: None,
        external_id: None,
        created_at: now,
        deleted_at: None,
    };
    storage.mail.ensure_mailbox(mailbox.tenant_id, mailbox.id, now).await?;
    Ok(mailbox)
}

async fn deliver(storage: &Arc<Storage>, mailboxes: &[Mailbox], letter: &Bytes) {
    let mut tasks = JoinSet::new();
    for mailbox in mailboxes {
        let (storage, mailbox, letter) = (Arc::clone(storage), mailbox.clone(), letter.clone());
        tasks.spawn(async move {
            for _ in 0..DELIVERED_IN_A_BATCH / WRITERS {
                let message = received(&letter, &mailbox, OffsetDateTime::now_utc());
                storage.mail.add(vec![message]).await.expect("the message is stored");
            }
        });
    }

    finish(tasks).await;
}

fn received(letter: &Bytes, mailbox: &Mailbox, received_at: OffsetDateTime) -> NewMailMessage {
    let placement = Placement {
        destination: MailDestination::Role(MailFolderRole::Inbox),
        kind: MailMessageKind::Received,
        flags: MailFlags::NONE,
        received_at,
    };
    MailContent::read(letter.clone()).for_mailbox(ids::new_id_at(received_at), mailbox, placement)
}

impl LargeMailbox {
    async fn fill(
        bench: &mut Bench,
        storage: &Arc<Storage>,
        letters: &mut LetterWriter,
        backend: &str,
    ) -> Result<Self> {
        let mailbox = open_mailbox(storage, "large@bench.test").await?;
        let mut newest = None;
        let name =
            format!("mailbox of {MESSAGES_IN_THE_LARGE_MAILBOX}: filled {STORED_IN_A_BATCH} at a time, {backend}");
        bench
            .measure_once(&name, MESSAGES_IN_THE_LARGE_MAILBOX, async || {
                for first in (0..MESSAGES_IN_THE_LARGE_MAILBOX).step_by(STORED_IN_A_BATCH) {
                    let numbers = first..first + STORED_IN_A_BATCH;
                    let messages = numbers.map(|number| {
                        let letter = letters.write(number);
                        received(&letter, &mailbox, letters.received_at(number))
                    });
                    let results = storage.mail.add(messages.collect()).await.expect("the messages are stored");
                    newest = results.into_iter().next_back();
                }
            })
            .await;
        let Some(MailStoreResult::Stored(newest)) = newest else {
            return Err("the large mailbox was not filled".into());
        };
        let usage = storage.mail.usage(&[mailbox.id]).await?;
        let change_sequence = usage.first().map_or(0, |usage| usage.change_sequence);
        Ok(Self { storage: Arc::clone(storage), inbox: newest.folder_id, mailbox, newest: *newest, change_sequence })
    }

    async fn measure_reading(&self, bench: &mut Bench, backend: &str) {
        let (mail, mailbox) = (&self.storage.mail, self.mailbox.id);
        let name = |what: &str| format!("mailbox of {MESSAGES_IN_THE_LARGE_MAILBOX}: {what}, {backend}");
        let list = name("first 50 conversations");
        bench
            .measure(&list, async || {
                mail.threads(mailbox, self.inbox, PAGE, None).await.expect("the folder is readable")
            })
            .await;
        let first = self.newest.uid / 2;
        let window = MailUids::Range(first..=first + PAGE as i64 - 1);
        let middle = name("50 messages from the middle, as a mail app reads them");
        bench
            .measure(&middle, async || {
                let messages = mail.folder_messages(mailbox, self.inbox, &window, 0, PAGE).await;
                messages.expect("the folder is readable")
            })
            .await;

        let of_text = |text: &str| MailQuery { text: Some(text.to_owned()), ..MailQuery::default() };
        let of_a_sender = MailQuery { from: Some("sender7@".to_owned()), ..of_text(COMMON_WORD) };
        let searches = [
            ("search for a common word", of_text(COMMON_WORD)),
            ("search for a rare word", of_text(RARE_WORD)),
            ("search for a common word of one sender", of_a_sender),
        ];
        for (what, query) in searches {
            bench
                .measure(&name(what), async || mail.search(mailbox, &query).await.expect("the search is answered"))
                .await;
        }

        let since = self.change_sequence - CHANGES_SINCE_THE_LAST_SYNC;
        for (what, since) in [("sync with nothing new", self.change_sequence), ("sync of 20 changes", since)] {
            bench
                .measure(&name(what), async || {
                    mail.changes(mailbox, since, STORED_IN_A_BATCH).await.expect("the changes are readable")
                })
                .await;
        }
    }

    async fn measure_changes(&self, bench: &mut Bench, backend: &str) {
        let name = format!("mailbox of {MESSAGES_IN_THE_LARGE_MAILBOX}: mark one message read or unread, {backend}");
        let mut is_seen = false;
        bench
            .measure(&name, async || {
                is_seen = !is_seen;
                let (set, clear) = if is_seen {
                    (MailFlags::SEEN, MailFlags::NONE)
                } else {
                    (MailFlags::NONE, MailFlags::SEEN)
                };
                let update = MailUpdate { set, clear, ..MailUpdate::default() };
                let now = OffsetDateTime::now_utc();
                let changed = self.storage.mail.update(self.mailbox.id, &[self.newest.id], update, now).await;
                changed.expect("the message is changed")
            })
            .await;
    }
}

impl LetterWriter {
    fn new() -> Self {
        let mut random = Random::new(1);
        let words = (0..WORDS)
            .map(|_| {
                let length = random.in_range(3..11);
                random.text("abcdeghiklmnopqrstuvxy", length)
            })
            .collect();
        let start = OffsetDateTime::now_utc() - Duration::minutes(MESSAGES_IN_THE_LARGE_MAILBOX as i64);
        Self { random, words, start }
    }

    fn received_at(&self, number: usize) -> OffsetDateTime {
        self.start + Duration::minutes(number as i64)
    }

    fn write(&mut self, number: usize) -> Bytes {
        let mut words: Vec<_> = (0..WORDS_IN_A_MESSAGE).map(|_| self.random.pick(&self.words).as_str()).collect();
        if number.is_multiple_of(MESSAGES_WITH_THE_COMMON_WORD) {
            words[WORDS_IN_A_MESSAGE / 2] = COMMON_WORD;
        }

        if number.is_multiple_of(MESSAGES_WITH_THE_RARE_WORD) {
            words[WORDS_IN_A_MESSAGE / 3] = RARE_WORD;
        }

        let subject = words[..5].join(" ");
        let body = words.chunks(10).map(|line| line.join(" ")).collect::<Vec<_>>().join("\r\n");
        let sender = self.random.below(SENDERS);
        let first = number - number % MESSAGES_IN_A_THREAD;
        let reply = if number == first {
            String::new()
        } else {
            format!("In-Reply-To: <{first}@dest.test>\r\nReferences: <{first}@dest.test>\r\n")
        };
        Bytes::from(format!(
            "From: Sender {sender} <sender{sender}@dest.test>\r\nTo: large@bench.test\r\nSubject: {subject}\r\n\
             Message-ID: <{number}@dest.test>\r\n{reply}MIME-Version: 1.0\r\n\
             Content-Type: text/plain; charset=utf-8\r\n\r\n{body}\r\n"
        ))
    }
}
