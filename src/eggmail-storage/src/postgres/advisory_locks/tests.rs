use std::collections::BTreeSet;

use super::{CONFIG_WRITE, MIGRATE, PARTITIONS, of_job};

#[test]
fn every_job_has_a_lock_of_its_own_that_all_nodes_agree_on() {
    let jobs = ["partitions.create", "retention.metadata", "retention.content", "stats.rollup", "mail.retention"];
    let keys: BTreeSet<i64> = jobs.iter().map(|job| of_job(job)).chain([MIGRATE, PARTITIONS, CONFIG_WRITE]).collect();
    assert_eq!(keys.len(), jobs.len() + 3);
    assert_eq!(of_job(""), 0x4547_4D4C_0000_1000 + 0x8422_2325);
}
