pub(crate) mod tables;

use crate::engine::Part;

pub(crate) const VERSION: i64 = 2;

pub(crate) const POSTGRES_STEPS: [(i64, &str, &str); 2] = [
    (1, "initial", include_str!("schema/postgres/v001_initial.sql")),
    (2, "company", include_str!("schema/postgres/v002_company.sql")),
];

pub(crate) fn sqlite_steps(part: Part) -> &'static [(i64, &'static str)] {
    match part {
        Part::Config => &[
            (1, include_str!("schema/sqlite/v001_config.sql")),
            (2, include_str!("schema/sqlite/v002_config.sql")),
        ],
        Part::Queue => &[(1, include_str!("schema/sqlite/v001_queue.sql"))],
        Part::Stats => &[(1, include_str!("schema/sqlite/v001_stats.sql"))],
        Part::History => &[(1, include_str!("schema/sqlite/v001_history.sql"))],
        Part::Mail => {
            &[(1, include_str!("schema/sqlite/v001_mail.sql")), (2, include_str!("schema/sqlite/v002_mail.sql"))]
        }
    }
}
