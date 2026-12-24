#![no_main]

use std::env;
use std::sync::LazyLock;

use eggmail_fuzz_targets::{FuzzTarget, find};
use libfuzzer_sys::fuzz_target;

const TARGET_VARIABLE: &str = "EGGMAIL_FUZZ_TARGET";

static TARGET: LazyLock<FuzzTarget> = LazyLock::new(|| {
    let name = env::var(TARGET_VARIABLE).unwrap_or_else(|_| panic!("{TARGET_VARIABLE} names the target"));
    find(&name).unwrap_or_else(|| panic!("there is no fuzz target {name:?}"))
});

fuzz_target!(|data: &[u8]| (TARGET.run)(data));
