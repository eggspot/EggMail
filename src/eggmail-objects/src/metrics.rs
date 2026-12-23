use eggmail_core::metrics::{Counter, Histogram, Instrument};

pub static REQUESTS: Counter = Counter::labeled(
    "mta.objects.requests",
    "{request}",
    "Requests to the object storage by operation (put, get, delete, list) and outcome (done, missing, refused, \
     unavailable)",
    &["operation", "outcome"],
);
pub static REQUEST_DURATION: Histogram = Histogram::of_seconds(
    "mta.objects.request.duration",
    "Duration of one request to the object storage",
    &["operation"],
);

pub static INSTRUMENTS: [Instrument; 2] =
    [Instrument::Counter(&REQUESTS), Instrument::Histogram(&REQUEST_DURATION)];
