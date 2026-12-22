use std::future::Future;
use std::sync::{Arc, Barrier};
use std::time::Duration;

use eggmail_core::SystemClock;
use tempfile::TempDir;
use tokio::task::JoinHandle;

use super::Writer;
use crate::engine::{Part, Row};
use crate::error::{Result, StorageError, StorageErrorKind};
use crate::options::{SqliteOptions, SqliteSyncMode};
use crate::sqlite::file::SqliteFile;

struct Opened {
    writer: Arc<Writer>,
    _directory: TempDir,
}

struct Blocked {
    release: Arc<Barrier>,
    command: JoinHandle<Result<()>>,
}

impl Blocked {
    async fn end(self) {
        tokio::task::spawn_blocking(move || self.release.wait()).await.expect("the writer goes on");
        self.command.await.expect("the command ends").expect("the command succeeds");
    }
}

impl Opened {
    async fn new(change: impl FnOnce(&mut SqliteOptions)) -> Self {
        let directory = TempDir::new().expect("a temporary folder");
        let mut options =
            SqliteOptions { data_directory: directory.path().to_path_buf(), ..SqliteOptions::default() };
        change(&mut options);
        let file = SqliteFile::new(Part::Queue, &options, options.sync_mode, false);
        let writer = Writer::start(&file, &options, Arc::new(SystemClock)).await.expect("the writer starts");
        let opened = Self { writer: Arc::new(writer), _directory: directory };
        opened.alone("CREATE TABLE sample (number INTEGER PRIMARY KEY)").await.expect("the table is created");
        opened
    }

    async fn block(&self) -> Blocked {
        let (started, release) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
        let barriers = (Arc::clone(&started), Arc::clone(&release));
        let writer = Arc::clone(&self.writer);
        let command = tokio::spawn(async move {
            writer
                .run(
                    barriers,
                    |_, (started, release)| {
                        Box::pin(async move {
                            started.wait();
                            release.wait();
                            Ok(())
                        })
                    },
                    false,
                )
                .await
        });
        tokio::task::spawn_blocking(move || started.wait()).await.expect("the writer is busy");
        Blocked { release, command }
    }

    fn start(&self, sql: impl Into<String>) -> JoinHandle<Result<u64>> {
        let (writer, sql) = (Arc::clone(&self.writer), sql.into());
        tokio::spawn(async move {
            writer.run(sql, |session, sql| Box::pin(session.execute(sql, &[])), false).await
        })
    }

    async fn alone(&self, script: &str) -> Result<()> {
        let script = script.to_owned();
        self.writer.run(script, |session, script| Box::pin(session.run_script(script)), true).await
    }

    async fn number(&self, sql: &str) -> i64 {
        let sql = sql.to_owned();
        let read = self.writer.run(sql, |session, sql| Box::pin(session.record(sql, &[], Row::int)), false);
        read.await.expect("the writer answers").expect("there is one row")
    }

    async fn until_waiting(&self, commands: usize) {
        let enough = async {
            while self.writer.waiting() < commands {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(30), enough).await.expect("the commands wait");
    }
}

fn insert(number: usize) -> String {
    format!("INSERT INTO sample VALUES ({number})")
}

async fn panic_unless_two(number: u32) -> Result<()> {
    assert_eq!(number, 2, "the command panics");
    Ok(())
}

async fn double_unless_seventh(number: u32) -> Result<u32> {
    if number % 10 == 7 { Err(StorageError::failed(format!("no {number}"))) } else { Ok(number * 2) }
}

fn run<F: Future<Output = ()>>(test: F) {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("a runtime starts");
    runtime.block_on(async { tokio::time::timeout(Duration::from_secs(60), test).await.expect("the test ends") });
}

#[test]
fn commands_that_wait_together_share_one_transaction() {
    for (max_batch, transactions) in [(512, 1), (8, 13)] {
        run(async {
            let opened = Opened::new(|options| options.writer_max_batch = max_batch).await;
            let blocked = opened.block().await;
            let commands: Vec<_> = (0..100).map(|number| opened.start(insert(number))).collect();
            opened.until_waiting(100).await;
            let before = opened.writer.activity().totals();
            blocked.end().await;
            for command in commands {
                assert_eq!(command.await.expect("the command ends").expect("the row is stored"), 1);
            }

            let after = opened.writer.activity().totals();
            assert_eq!(after.batches - before.batches, 1 + transactions);
            assert_eq!(after.commands - before.commands, 101);
            assert_eq!(after.largest_batch, max_batch.min(100) as u64);
            assert_eq!(after.failed_batches, 0);
            assert_eq!(opened.number("SELECT count(*) FROM sample").await, 100);
        });
    }
}

#[test]
fn a_full_queue_makes_callers_wait() {
    run(async {
        let opened = Opened::new(|options| options.writer_queue_capacity = 4).await;
        let blocked = opened.block().await;
        let commands: Vec<_> = (0..20).map(|number| opened.start(insert(number))).collect();
        opened.until_waiting(4).await;
        assert!(commands.iter().all(|command| !command.is_finished()));
        let impatient = tokio::time::timeout(Duration::from_millis(50), opened.start(insert(99))).await;
        assert!(impatient.is_err());
        let abandoned = opened.writer.run((), |session, ()| Box::pin(session.execute("DELETE FROM sample", &[])), false);
        assert!(tokio::time::timeout(Duration::from_millis(50), abandoned).await.is_err());
        blocked.end().await;
        for command in commands {
            command.await.expect("the command ends").expect("the row is stored");
        }

        assert!(opened.number("SELECT count(*) FROM sample").await >= 20);
        assert_eq!(opened.writer.waiting(), 0);
    });
}

#[test]
fn a_command_that_fails_does_not_fail_the_others_of_its_transaction() {
    run(async {
        let opened = Opened::new(|_| {}).await;
        opened.start(insert(1)).await.expect("the command ends").expect("the row is stored");
        let blocked = opened.block().await;
        let first = opened.start(insert(2));
        let conflicting = opened.start(insert(1));
        let writer = Arc::clone(&opened.writer);
        let panicking = tokio::spawn(async move { writer.run(1, |_, number| Box::pin(panic_unless_two(*number)), false).await });
        let last = opened.start(insert(3));
        opened.until_waiting(4).await;
        blocked.end().await;
        assert_eq!(first.await.expect("the command ends").expect("the row is stored"), 1);
        assert_eq!(last.await.expect("the command ends").expect("the row is stored"), 1);
        assert!(conflicting.await.expect("the command ends").expect_err("the row exists").is_conflict());
        let stopped = panicking.await.expect("only the command panics").expect_err("the panic is reported");
        assert_eq!(stopped.kind(), StorageErrorKind::Failed);
        assert!(opened.writer.activity().totals().failed_batches >= 1);
        assert_eq!(opened.number("SELECT count(*) FROM sample").await, 3);
    });
}

#[test]
fn a_transaction_that_cannot_be_committed_is_undone() {
    run(async {
        let opened = Opened::new(|_| {}).await;
        let script = "PRAGMA foreign_keys = ON; CREATE TABLE parent (id INTEGER PRIMARY KEY); CREATE TABLE child \
            (parent INTEGER REFERENCES parent (id) DEFERRABLE INITIALLY DEFERRED)";
        opened.alone(script).await.expect("the tables are created");
        let blocked = opened.block().await;
        let first = opened.start(insert(1));
        let orphan = opened.start("INSERT INTO child VALUES (999)");
        let last = opened.start(insert(2));
        opened.until_waiting(3).await;
        blocked.end().await;
        first.await.expect("the command ends").expect("the row is stored");
        last.await.expect("the command ends").expect("the row is stored");
        assert!(orphan.await.expect("the command ends").expect_err("the parent is missing").is_conflict());
        opened.start(insert(3)).await.expect("the command ends").expect("the writer goes on");
        assert_eq!(opened.number("SELECT count(*) FROM sample").await, 3);
        assert_eq!(opened.number("SELECT count(*) FROM child").await, 0);
    });
}

#[test]
fn every_caller_gets_its_own_answer() {
    run(async {
        let opened = Opened::new(|_| {}).await;
        for _ in 0..8 {
            let commands: Vec<_> = (0..150_u32)
                .map(|number| {
                    let writer = Arc::clone(&opened.writer);
                    tokio::spawn(async move {
                        writer.run(number, |_, number| Box::pin(double_unless_seventh(*number)), false).await
                    })
                })
                .collect();
            for (number, command) in (0..).zip(commands) {
                match command.await.expect("the command ends") {
                    Ok(answer) => assert_eq!(answer, number * 2),
                    Err(error) => assert_eq!(error.to_string(), format!("no {number}")),
                }
            }
        }
    });
}

#[test]
fn an_exclusive_command_runs_outside_a_transaction() {
    run(async {
        let opened = Opened::new(|_| {}).await;
        opened.alone("VACUUM").await.expect("the file is rebuilt");
        opened.start("VACUUM").await.expect("the command ends").expect_err("a transaction is open");
        opened.start(insert(1)).await.expect("the command ends").expect("the writer goes on");
    });
}

#[test]
fn closing_finishes_what_waits_and_refuses_what_comes_later() {
    run(async {
        let opened = Opened::new(|options| options.sync_mode = SqliteSyncMode::Full).await;
        let blocked = opened.block().await;
        let commands: Vec<_> = (0..5).map(|number| opened.start(insert(number))).collect();
        opened.until_waiting(5).await;
        let writer = Arc::clone(&opened.writer);
        let closing = tokio::spawn(async move { writer.close().await });
        blocked.end().await;
        closing.await.expect("the writer closes");
        for command in commands {
            command.await.expect("the command ends").expect("the row is stored");
        }

        let late = opened.start(insert(6)).await.expect("the command ends").expect_err("the writer is closed");
        assert_eq!(late.kind(), StorageErrorKind::Unavailable);
    });
}
