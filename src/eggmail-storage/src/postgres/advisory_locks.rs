const PREFIX: i64 = 0x4547_4D4C_0000_0000;
const JOBS: i64 = PREFIX + 0x1000;

pub(crate) const MIGRATE: i64 = PREFIX + 1;
pub(crate) const PARTITIONS: i64 = PREFIX + 2;
pub(crate) const CONFIG_WRITE: i64 = PREFIX + 3;

pub(crate) fn of_job(name: &str) -> i64 {
    let hash = name
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    JOBS + (hash & 0xffff_ffff).cast_signed()
}

#[cfg(test)]
mod tests;
