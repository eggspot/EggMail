use std::sync::{Mutex, PoisonError};

use time::OffsetDateTime;
use uuid::Uuid;

use crate::instants;

const HIGHEST_COUNTER: u16 = 0xfff;

struct LastId {
    milliseconds: i64,
    counter: u16,
}

static LAST: Mutex<LastId> = Mutex::new(LastId { milliseconds: -1, counter: 0 });

pub(crate) fn next(at: OffsetDateTime) -> Uuid {
    let (milliseconds, counter) = next_position(instants::to_milliseconds(at));
    let mut bytes = *Uuid::new_v4().as_bytes();
    bytes[..6].copy_from_slice(&milliseconds.to_be_bytes()[2..]);
    bytes[6..8].copy_from_slice(&(0x7000 | counter).to_be_bytes());
    Uuid::from_bytes(bytes)
}

fn next_position(milliseconds: i64) -> (i64, u16) {
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if milliseconds > last.milliseconds {
        *last = LastId { milliseconds, counter: 0 };
    } else if last.counter == HIGHEST_COUNTER {
        *last = LastId { milliseconds: last.milliseconds + 1, counter: 0 };
    } else {
        last.counter += 1;
    }

    (last.milliseconds, last.counter)
}

#[cfg(test)]
mod tests;
