use std::net::IpAddr;
use std::path::PathBuf;
use std::time::Duration;

use eggmail_core::IpNetwork;
use eggmail_smtp_server::{ListenerMode, ListenerRole};
use eggmail_storage::options::{HistoryMode, QueuePersistence, SqliteSyncMode, StorageBackend};

const SECONDS_PER_DAY: u64 = 24 * 60 * 60;

pub trait SettingValue: Sized {
    fn parse(text: &str) -> Option<Self>;

    fn expected() -> String;
}

macro_rules! whole_numbers {
    ($($number:ty),+) => {$(
        impl SettingValue for $number {
            fn parse(text: &str) -> Option<Self> {
                text.trim().parse().ok()
            }

            fn expected() -> String {
                format!("a whole number from 0 to {}", <$number>::MAX)
            }
        }
    )+};
}

whole_numbers!(u8, u16, u32, u64, usize);

macro_rules! named_values {
    ($value:ty { $($name:literal => $variant:expr),+ $(,)? }) => {
        impl $crate::settings::values::SettingValue for $value {
            fn parse(text: &str) -> Option<Self> {
                let text = text.trim();
                $(if text.eq_ignore_ascii_case($name) {
                    return Some($variant);
                })+
                None
            }

            fn expected() -> String {
                format!("one of {}", [$($name),+].join(", "))
            }
        }
    };
}

pub(crate) use named_values;

named_values!(bool { "true" => true, "false" => false });
named_values!(ListenerMode {
    "StartTls" => Self::StartTls,
    "Implicit" => Self::Implicit,
    "Plain" => Self::Plain,
});
named_values!(ListenerRole {
    "Submission" => Self::Submission,
    "Bounce" => Self::Bounce,
    "Inbound" => Self::Inbound,
});
named_values!(StorageBackend { "Sqlite" => Self::Sqlite, "Postgres" => Self::Postgres });
named_values!(HistoryMode { "Full" => Self::Full, "StatsOnly" => Self::StatsOnly });
named_values!(SqliteSyncMode { "Off" => Self::Off, "Normal" => Self::Normal, "Full" => Self::Full });
named_values!(QueuePersistence { "Persistent" => Self::Persistent, "Memory" => Self::Memory });

impl SettingValue for i64 {
    fn parse(text: &str) -> Option<Self> {
        text.trim().parse().ok()
    }

    fn expected() -> String {
        "a whole number".to_owned()
    }
}

impl SettingValue for f64 {
    fn parse(text: &str) -> Option<Self> {
        text.trim().parse().ok().filter(|number: &f64| number.is_finite())
    }

    fn expected() -> String {
        "a number".to_owned()
    }
}

impl SettingValue for String {
    fn parse(text: &str) -> Option<Self> {
        Some(text.to_owned())
    }

    fn expected() -> String {
        "text".to_owned()
    }
}

impl SettingValue for PathBuf {
    fn parse(text: &str) -> Option<Self> {
        Some(Self::from(text.trim()))
    }

    fn expected() -> String {
        "a path".to_owned()
    }
}

impl SettingValue for IpAddr {
    fn parse(text: &str) -> Option<Self> {
        text.trim().trim_start_matches('[').trim_end_matches(']').parse().ok()
    }

    fn expected() -> String {
        "an IP address".to_owned()
    }
}

impl SettingValue for IpNetwork {
    fn parse(text: &str) -> Option<Self> {
        text.trim().parse().ok()
    }

    fn expected() -> String {
        "a network in CIDR form (for example 10.0.0.0/8)".to_owned()
    }
}

impl SettingValue for Duration {
    fn parse(text: &str) -> Option<Self> {
        parse_time_span(text.trim())
    }

    fn expected() -> String {
        "a time span of 0 or more such as 00:00:30 (hours:minutes:seconds) or 1.12:00:00 (with days)".to_owned()
    }
}

fn parse_time_span(text: &str) -> Option<Duration> {
    let Some((hours, rest)) = text.split_once(':') else {
        return Some(Duration::from_secs(whole(text)?.checked_mul(SECONDS_PER_DAY)?));
    };
    let (days, hours) = match hours.split_once('.') {
        Some((days, hours)) => (whole(days)?, hours),
        None => (0, hours),
    };
    let (minutes, seconds) = rest.split_once(':').unwrap_or((rest, "0"));
    let (seconds, fraction) = seconds.split_once('.').unwrap_or((seconds, "0"));
    let (hours, minutes, seconds) = (below(hours, 24)?, below(minutes, 60)?, below(seconds, 60)?);
    let whole_seconds = days.checked_mul(SECONDS_PER_DAY)?.checked_add(hours * 3600 + minutes * 60 + seconds)?;
    Some(Duration::new(whole_seconds, nanoseconds(fraction)?))
}

fn whole(digits: &str) -> Option<u64> {
    let is_number = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
    is_number.then(|| digits.parse().ok()).flatten()
}

fn below(digits: &str, limit: u64) -> Option<u64> {
    whole(digits).filter(|number| *number < limit)
}

fn nanoseconds(fraction: &str) -> Option<u32> {
    whole(fraction)?;
    format!("{fraction:0<9}").get(..9)?.parse().ok()
}

pub fn time_span_text(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let (days, rest) = (seconds / SECONDS_PER_DAY, seconds % SECONDS_PER_DAY);
    let clock = format!("{:02}:{:02}:{:02}", rest / 3600, rest / 60 % 60, rest % 60);
    let day_part = if days > 0 { format!("{days}.") } else { String::new() };
    match duration.subsec_nanos() / 100 {
        0 => format!("{day_part}{clock}"),
        fraction => format!("{day_part}{clock}.{fraction:07}"),
    }
}

#[cfg(test)]
mod tests;
