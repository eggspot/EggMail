pub(crate) mod tables;

use crate::engine::Part;

pub(crate) const VERSION: i64 = 1;

pub(crate) const POSTGRES_STEPS: [(i64, &str, &str); 1] =
    [(1, "initial", include_str!("schema/postgres/v001_initial.sql"))];

pub(crate) fn sqlite(part: Part) -> &'static str {
    match part {
        Part::Config => include_str!("schema/sqlite/v001_config.sql"),
        Part::Queue => include_str!("schema/sqlite/v001_queue.sql"),
        Part::Stats => include_str!("schema/sqlite/v001_stats.sql"),
        Part::History => include_str!("schema/sqlite/v001_history.sql"),
        Part::Mail => include_str!("schema/sqlite/v001_mail.sql"),
    }
}
