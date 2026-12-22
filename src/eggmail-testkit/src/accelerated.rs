use std::env;
use std::str::FromStr;

pub fn scaled(count: usize) -> usize {
    count * setting("EGGMAIL_ACCEL_SCALE").filter(|scale| *scale >= 1).unwrap_or(1)
}

pub fn seed(otherwise: u64) -> u64 {
    setting("EGGMAIL_ACCEL_SEED").unwrap_or(otherwise)
}

fn setting<T: FromStr>(name: &str) -> Option<T> {
    env::var(name).ok()?.parse().ok()
}
