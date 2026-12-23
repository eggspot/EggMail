use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use aws_lc_rs::digest::{SHA256, digest};
use eggmail_core::hex;
use eggmail_fuzz_targets::{FuzzTarget, find};
use eggmail_testkit::finishes_within;

const HANG_LIMIT: Duration = Duration::from_secs(10 * 60);
const LONGEST_SHOWN_INPUT: usize = 1024;

#[derive(Default)]
struct LastInput {
    origin: String,
    content: Vec<u8>,
}

pub(crate) struct Runner {
    pub(crate) target: FuzzTarget,
    last_input: Arc<Mutex<LastInput>>,
}

impl Runner {
    pub(crate) fn run(&self, origin: impl Into<String>, content: &[u8]) {
        *lock(&self.last_input) = LastInput { origin: origin.into(), content: content.to_vec() };
        (self.target.run)(content);
    }
}

pub(crate) fn guarded(name: &str, work: impl FnOnce(&Runner) + Send + 'static) {
    let last_input = Arc::new(Mutex::new(LastInput::default()));
    let runner = Runner { target: find(name).expect("a fuzz target"), last_input: Arc::clone(&last_input) };
    let outcome = catch_unwind(AssertUnwindSafe(|| finishes_within(HANG_LIMIT, move || work(&runner))));
    if outcome.is_err() {
        let last_input = lock(&last_input);
        panic!("{name} failed on {}: {}", last_input.origin, saved_or_shown(&last_input.content));
    }
}

fn saved_or_shown(input: &[u8]) -> String {
    let advice = format!("add it to fuzz/regressions once fixed ({} bytes)", input.len());
    if input.len() <= LONGEST_SHOWN_INPUT {
        return format!("{advice}, in hexadecimal: {}", hex::encode(input));
    }

    let folder = std::env::temp_dir().join("eggmail-fuzz-failures");
    fs::create_dir_all(&folder).expect("a folder for the failed input");
    let file = folder.join(corpus_name(input));
    fs::write(&file, input).expect("a file for the failed input");
    format!("{advice}, saved as {}", file.display())
}

pub(crate) fn corpus_name(content: &[u8]) -> String {
    hex::encode(&digest(&SHA256, content).as_ref()[..20])
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
