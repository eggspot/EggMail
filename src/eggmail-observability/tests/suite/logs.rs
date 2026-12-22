use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use eggmail_core::{LogLevel, MtaLog};
use eggmail_observability::{ConsoleLog, LogFanOut};
use eggmail_testkit::{ManualClock, RecordedLog};
use time::macros::datetime;

#[derive(Clone, Default)]
struct Written(Arc<Mutex<Vec<u8>>>);

impl Written {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().expect("a readable output").clone()).expect("UTF-8")
    }
}

impl Write for Written {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("a writable output").write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn console(minimum: LogLevel) -> (ConsoleLog, Written) {
    let written = Written::default();
    let clock = Arc::new(ManualClock::starting_at(datetime!(2026-10-12 08:00:00.25 UTC)));
    (ConsoleLog::new(minimum, clock, Box::new(written.clone())), written)
}

#[test]
fn each_record_is_one_line_of_json() {
    let (log, written) = console(LogLevel::Information);
    log.write(LogLevel::Warning, "smtp.server", "a \"quoted\"\r\nline", None);
    log.write(LogLevel::Error, "delivery", "failed", Some(&io::Error::other("the disk is full")));
    let expected = concat!(
        r#"{"Timestamp":"2026-10-12T08:00:00.250Z","LogLevel":"Warning","Category":"Mta.smtp.server","#,
        r#""Message":"a \"quoted\"\r\nline"}"#,
        "\n",
        r#"{"Timestamp":"2026-10-12T08:00:00.250Z","LogLevel":"Error","Category":"Mta.delivery","#,
        r#""Message":"failed","Exception":"the disk is full"}"#,
        "\n",
    );
    assert_eq!(written.text(), expected);
}

#[test]
fn records_below_the_minimum_level_are_not_written() {
    let levels =
        [LogLevel::Trace, LogLevel::Debug, LogLevel::Information, LogLevel::Warning, LogLevel::Error];
    for (enabled_from, minimum) in levels.into_iter().enumerate() {
        let (log, written) = console(minimum);
        for (number, level) in levels.into_iter().enumerate() {
            assert_eq!(log.is_enabled(level), number >= enabled_from);
            log.write(level, "test", "text", None);
        }

        assert_eq!(written.text().lines().count(), levels.len() - enabled_from);
    }
}

#[test]
fn a_record_goes_to_every_log_that_takes_its_level() {
    let recorded = Arc::new(RecordedLog::default());
    let (errors_only, written) = console(LogLevel::Error);
    let both = LogFanOut::new(vec![recorded.clone(), Arc::new(errors_only)]);
    assert!(both.is_enabled(LogLevel::Debug));
    both.write(LogLevel::Debug, "test", "detail", None);
    both.write(LogLevel::Error, "test", "problem", None);
    assert_eq!(recorded.entries().len(), 2);
    assert_eq!(written.text().lines().count(), 1);
    assert!(!LogFanOut::new(Vec::new()).is_enabled(LogLevel::Error));
}
