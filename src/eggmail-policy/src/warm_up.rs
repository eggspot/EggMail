use time::Date;

pub const DAILY_CAPS: [i64; 11] = [50, 100, 200, 400, 800, 1_500, 3_000, 5_000, 10_000, 20_000, 40_000];

pub fn daily_cap(first_day: Date, today: Date) -> Option<i64> {
    let day = i64::from(today.to_julian_day()) - i64::from(first_day.to_julian_day());
    DAILY_CAPS.get(usize::try_from(day).unwrap_or(0)).copied()
}
