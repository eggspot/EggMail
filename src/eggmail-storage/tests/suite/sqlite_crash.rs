use std::collections::HashSet;
use std::env;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::str::FromStr as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eggmail_storage::options::{SqliteSyncMode, StorageOptions};
use eggmail_storage::records::{AcceptedMessage, DeliveryAttempt, DeliveryOutcome};
use eggmail_storage::{Storage, StorageEnvironment};
use eggmail_testkit::Random;
use tempfile::TempDir;
use time::OffsetDateTime;
use tokio::runtime::Runtime;
use uuid::Uuid;

use crate::harness::{DAY, MINUTE, TENANT_A, message_at};

const ROLE: &str = "EGGMAIL_TEST_PROCESS_ROLE";
const DIRECTORY: &str = "EGGMAIL_TEST_PROCESS_DIRECTORY";
const SYNC: &str = "EGGMAIL_TEST_PROCESS_SYNC";
const PRODUCER: &str = "producer";
const WORKER: &str = "worker";
const LONGEST_LIFE: Duration = Duration::from_secs(90);
const PRODUCERS: usize = 8;

fn runtime() -> Runtime {
    tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().expect("a runtime starts")
}

fn sync_named(name: &str) -> SqliteSyncMode {
    let modes = [SqliteSyncMode::Off, SqliteSyncMode::Normal, SqliteSyncMode::Full];
    modes.into_iter().find(|mode| mode.name() == name).expect("a known sync mode")
}

async fn open(directory: &Path, sync: SqliteSyncMode) -> Storage {
    let mut options = StorageOptions::default();
    options.sqlite.data_directory = directory.to_path_buf();
    options.sqlite.sync_mode = sync;
    options.sqlite.stats_flush_interval = Duration::ZERO;
    Storage::open(options, StorageEnvironment::default()).await.expect("the store opens")
}

fn message(size: usize) -> AcceptedMessage {
    message_at(OffsetDateTime::now_utc(), &["rcpt@example.org"], Random::new(1).bytes(size).into())
}

fn say(line: &str) {
    let mut output = std::io::stdout().lock();
    output.write_all(format!("\n{line}\n").as_bytes()).expect("the other process listens");
    output.flush().expect("the other process listens");
}

async fn produce(storage: Arc<Storage>) {
    loop {
        let message = message(4096);
        let id = message.message_id;
        storage.queue.accept(message).await.expect("the message is accepted");
        say(&format!("ACCEPTED {id}"));
    }
}

async fn work(storage: Arc<Storage>) {
    for round in 1_usize.. {
        let message = message(1024);
        let delivery_id = message.recipients[0].delivery_id;
        storage.queue.accept(message).await.expect("the message is accepted");
        say(&format!("ACCEPTED {delivery_id}"));
        if !round.is_multiple_of(3) {
            continue;
        }

        let now = OffsetDateTime::now_utc();
        let claimed = storage.queue.claim("worker", 2, now, 5 * MINUTE).await.expect("deliveries are claimed");
        for delivery in &claimed {
            say(&format!("CLAIMED {}", delivery.delivery_id));
        }

        let Some(first) = claimed.first().map(|delivery| delivery.delivery_id) else {
            continue;
        };
        say(&format!("RECORDING {first}"));
        record_delivered(&storage, first).await;
        say(&format!("RECORDED {first}"));
    }
}

async fn record_delivered(storage: &Storage, delivery_id: Uuid) {
    let attempt = DeliveryAttempt::new(delivery_id, DeliveryOutcome::Delivered, OffsetDateTime::now_utc());
    storage.queue.record_attempt(attempt).await.expect("the attempt is recorded");
}

#[test]
#[ignore = "runs only as the process that another test kills"]
fn process_to_kill() {
    let (Ok(role), Some(directory), Ok(sync)) = (env::var(ROLE), env::var_os(DIRECTORY), env::var(SYNC)) else {
        return;
    };
    runtime().block_on(async {
        let storage = Arc::new(open(Path::new(&directory), sync_named(&sync)).await);
        say("READY");
        let running = async {
            if role == WORKER {
                return work(storage).await;
            }

            let producers: Vec<_> = (0..PRODUCERS).map(|_| tokio::spawn(produce(Arc::clone(&storage)))).collect();
            for producer in producers {
                producer.await.expect("a producer never ends");
            }
        };
        let _ = tokio::time::timeout(LONGEST_LIFE, running).await;
    });
}

#[derive(Default)]
struct Heard {
    accepted: Vec<Uuid>,
    claimed: HashSet<Uuid>,
    recorded: HashSet<Uuid>,
    recording: Option<Uuid>,
}

impl Heard {
    fn hear(&mut self, line: &str) {
        let Some((event, id)) = line.split_once(' ') else {
            return;
        };
        let Ok(id) = Uuid::from_str(id) else {
            return;
        };
        match event {
            "ACCEPTED" => self.accepted.push(id),
            "CLAIMED" => drop(self.claimed.insert(id)),
            "RECORDING" => self.recording = Some(id),
            "RECORDED" => drop(self.recorded.insert(id)),
            _ => {}
        }
    }
}

struct RunningProcess {
    process: Child,
    output: BufReader<ChildStdout>,
}

impl RunningProcess {
    fn start(role: &str, directory: &Path, sync: SqliteSyncMode) -> Self {
        let mut process = Command::new(env::current_exe().expect("this test has a file"))
            .args(["sqlite_crash::process_to_kill", "--exact", "--ignored", "--nocapture"])
            .env(ROLE, role)
            .env(DIRECTORY, directory)
            .env(SYNC, sync.name())
            .stdout(Stdio::piped())
            .spawn()
            .expect("the process starts");
        let output = BufReader::new(process.stdout.take().expect("its output is read"));
        let mut running = Self { process, output };
        while running.next_line().expect("the process gets ready") != "READY" {}
        running
    }

    fn next_line(&mut self) -> Option<String> {
        let mut line = String::new();
        let length = self.output.read_line(&mut line).expect("the output is text");
        (length > 0).then(|| line.trim_end().to_owned())
    }

    fn kill_after(mut self, is_enough: impl Fn(&Heard) -> bool) -> Heard {
        let mut heard = Heard::default();
        let started = Instant::now();
        while !is_enough(&heard) && started.elapsed() < Duration::from_secs(30) {
            heard.hear(&self.next_line().expect("the process still runs"));
        }

        self.process.kill().expect("the process is killed");
        self.process.wait().expect("the process ended");
        while let Some(line) = self.next_line() {
            heard.hear(&line);
        }

        heard
    }
}

fn assert_intact(directory: &Path) {
    for file in ["queue.db", "history.db"] {
        let connection = rusqlite::Connection::open(directory.join(file)).expect("the file opens");
        let answer: String =
            connection.query_row("PRAGMA integrity_check", [], |row| row.get(0)).expect("the file is checked");
        assert_eq!(answer, "ok", "{file}");
    }
}

fn kill_a_producer(sync: SqliteSyncMode, enough: usize) {
    let directory = TempDir::new().expect("a temporary folder");
    let process = RunningProcess::start(PRODUCER, directory.path(), sync);
    let heard = process.kill_after(|heard| heard.accepted.len() >= enough);
    assert!(heard.accepted.len() >= 10, "only {} messages were accepted", heard.accepted.len());

    runtime().block_on(async {
        let storage = open(directory.path(), sync).await;
        assert!(storage.quarantined_files().is_empty());
        let tomorrow = OffsetDateTime::now_utc() + DAY;
        let claimed = storage.queue.claim("after", 100_000, tomorrow, MINUTE).await.expect("the queue is readable");
        let waiting: HashSet<Uuid> = claimed.iter().map(|delivery| delivery.message_id).collect();
        for id in &heard.accepted {
            assert!(waiting.contains(id), "message {id} was acknowledged and is not in the queue");
            assert!(storage.queue.raw(*id).await.expect("the spool is readable").is_some(), "{id} has no body");
        }

        for id in heard.accepted.iter().take(25) {
            assert!(storage.history.message(TENANT_A, *id).await.expect("readable").is_some(), "{id} has no history");
        }

        storage.close().await;
    });
    assert_intact(directory.path());
}

async fn check_queue_after_kill(storage: &Storage, heard: &Heard, when: &str) {
    assert!(storage.quarantined_files().is_empty(), "{when}");
    let now = OffsetDateTime::now_utc();
    let queue = storage.queue.claim("after", 100_000, now, 5 * MINUTE).await.expect("the queue is readable");
    let waiting: HashSet<Uuid> = queue.iter().map(|delivery| delivery.delivery_id).collect();
    let accepted: HashSet<Uuid> = heard.accepted.iter().copied().collect();
    let missing: Vec<Uuid> = accepted.iter().copied().filter(|id| !waiting.contains(id)).collect();
    let lost: Vec<Uuid> = missing.into_iter().filter(|id| !heard.recorded.contains(id)).collect();
    assert!(lost.is_empty() || lost == Vec::from_iter(heard.recording), "{when}: {lost:?} are lost");
    assert!(heard.recorded.is_disjoint(&waiting), "{when}: a delivered message is still in the queue");
    assert!(waiting.difference(&accepted).count() <= 1, "{when}: more is waiting than one accept in flight");

    let mut in_doubt_unheard = 0;
    for delivery in queue.iter().filter(|delivery| accepted.contains(&delivery.delivery_id)) {
        if heard.claimed.contains(&delivery.delivery_id) {
            assert!(delivery.possible_duplicate, "{when}: a delivery of the killed process is not in doubt");
        } else {
            in_doubt_unheard += usize::from(delivery.possible_duplicate);
        }
    }

    assert!(in_doubt_unheard <= 2, "{when}: {in_doubt_unheard} deliveries are in doubt for no reason");
    for delivery in &queue {
        record_delivered(storage, delivery.delivery_id).await;
    }

    let left = storage.queue.statistics().await.expect("the queue is readable");
    assert_eq!((left.queued, left.leased, left.deferred, left.spool_bytes), (0, 0, 0, 0), "{when}");
}

fn kill_a_worker_twice(sync: SqliteSyncMode, enough: usize) {
    let directory = TempDir::new().expect("a temporary folder");
    for cycle in 0..2 {
        let process = RunningProcess::start(WORKER, directory.path(), sync);
        let heard =
            process.kill_after(|heard| heard.accepted.len() >= enough && !heard.recorded.is_empty());
        assert!(heard.accepted.len() >= 10 && !heard.recorded.is_empty(), "the process did too little");
        runtime().block_on(async {
            let storage = open(directory.path(), sync).await;
            check_queue_after_kill(&storage, &heard, &format!("cycle {cycle}")).await;
            storage.close().await;
        });
    }

    assert_intact(directory.path());
}

#[test]
fn acknowledged_mail_survives_a_killed_process_without_sync() {
    kill_a_producer(SqliteSyncMode::Off, 400);
}

#[test]
fn acknowledged_mail_survives_a_killed_process_with_normal_sync() {
    kill_a_producer(SqliteSyncMode::Normal, 400);
}

#[test]
fn acknowledged_mail_survives_a_killed_process_with_full_sync() {
    kill_a_producer(SqliteSyncMode::Full, 40);
}

#[test]
fn a_killed_worker_leaves_only_doubts_without_sync() {
    kill_a_worker_twice(SqliteSyncMode::Off, 120);
}

#[test]
fn a_killed_worker_leaves_only_doubts_with_full_sync() {
    kill_a_worker_twice(SqliteSyncMode::Full, 30);
}
