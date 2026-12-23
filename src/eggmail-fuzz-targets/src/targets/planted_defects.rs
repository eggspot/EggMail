use std::thread;
use std::time::Duration;

const TRIGGER: u8 = b'B';

pub(crate) fn crash(input: &[u8]) {
    assert_ne!(input.first(), Some(&TRIGGER), "the planted crash");
}

pub(crate) fn hang(input: &[u8]) {
    while input.first() == Some(&TRIGGER) {
        thread::sleep(Duration::from_secs(1));
    }
}
