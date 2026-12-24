use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use uuid::Uuid;

#[derive(Clone)]
pub struct Jitter {
    draw_fraction: Arc<dyn Fn() -> f64 + Send + Sync>,
}

impl Default for Jitter {
    fn default() -> Self {
        Self::drawing(random_fraction)
    }
}

impl fmt::Debug for Jitter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Jitter")
    }
}

impl Jitter {
    pub fn drawing(draw_fraction: impl Fn() -> f64 + Send + Sync + 'static) -> Self {
        Self { draw_fraction: Arc::new(draw_fraction) }
    }

    pub fn fixed(fraction: f64) -> Self {
        Self::drawing(move || fraction)
    }

    pub fn spread(&self, delay: Duration, share: f64) -> Duration {
        let offset = ((self.draw_fraction)() * 2.0 - 1.0) * share;
        delay.mul_f64((1.0 + offset).max(0.0))
    }

    pub fn up_to(&self, longest: Duration) -> Duration {
        longest.mul_f64((self.draw_fraction)().clamp(0.0, 1.0))
    }
}

fn random_fraction() -> f64 {
    const FRACTION_BITS: u32 = 53;
    let random = Uuid::new_v4().as_u64_pair().1 & ((1 << FRACTION_BITS) - 1);
    random as f64 / (1_u64 << FRACTION_BITS) as f64
}
