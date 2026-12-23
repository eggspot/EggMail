pub mod purge;

use std::time::Duration;

pub const RESTORABLE_FOR: Duration = Duration::from_hours(30 * 24);
