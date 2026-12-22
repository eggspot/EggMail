use std::fmt::{self, Display, Formatter, Write};

use eggmail_core::metrics::{Description, Distribution, Series};

use crate::metric_catalog::{MetricReading, Number, Readings};

pub const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

pub fn render(readings: &[MetricReading]) -> String {
    let mut families: Vec<_> = readings.iter().map(Family::of).collect();
    families.sort_by(|a, b| a.name.cmp(&b.name));
    families.iter().map(Family::to_string).collect()
}

struct Family<'r> {
    name: String,
    help: &'static str,
    kind: &'static str,
    samples: Vec<Sample<'r>>,
}

struct Sample<'r> {
    labels: Vec<String>,
    value: Value<'r>,
}

enum Value<'r> {
    Number(Number),
    Distribution(&'r Distribution),
}

impl<'r> Family<'r> {
    fn of(reading: &'r MetricReading) -> Self {
        let MetricReading { description, readings } = reading;
        let (kind, suffix, mut samples) = match readings {
            Readings::Counter(series) => {
                ("counter", "_total", samples(description, series, |value| Value::Number(*value)))
            }
            Readings::Gauge(series) => ("gauge", "", samples(description, series, |value| Value::Number(*value))),
            Readings::Histogram(series) => ("histogram", "", samples(description, series, Value::Distribution)),
        };
        samples.sort_by(|a, b| a.labels.cmp(&b.labels));
        Self { name: name_of(description, suffix), help: description.help, kind, samples }
    }
}

impl Display for Family<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let Self { name, help, kind, samples } = self;
        writeln!(f, "# HELP {name} {}", help.replace('\\', "\\\\").replace('\n', "\\n"))?;
        writeln!(f, "# TYPE {name} {kind}")?;
        for Sample { labels, value } in samples {
            match value {
                Value::Number(number) => writeln!(f, "{name}{} {}", Labels(labels, None), Text(*number))?,
                Value::Distribution(distribution) => write_distribution(f, name, labels, distribution)?,
            }
        }

        Ok(())
    }
}

fn write_distribution(
    f: &mut Formatter<'_>,
    name: &str,
    labels: &[String],
    distribution: &Distribution,
) -> fmt::Result {
    let Distribution { bounds, counts, sum } = distribution;
    let mut total = 0;
    for (bound, count) in bounds.iter().copied().chain([f64::INFINITY]).zip(counts) {
        total += count;
        writeln!(f, "{name}_bucket{} {total}", Labels(labels, Some(bound)))?;
    }

    writeln!(f, "{name}_sum{} {}", Labels(labels, None), Text(Number::Decimal(*sum)))?;
    writeln!(f, "{name}_count{} {total}", Labels(labels, None))
}

struct Labels<'l>(&'l [String], Option<f64>);

impl Display for Labels<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let Self(labels, bound) = self;
        if labels.is_empty() && bound.is_none() {
            return Ok(());
        }

        f.write_char('{')?;
        f.write_str(&labels.join(","))?;
        if let Some(bound) = bound {
            let separator = if labels.is_empty() { "" } else { "," };
            write!(f, "{separator}le=\"{}\"", Text(Number::Decimal(*bound)))?;
        }

        f.write_char('}')
    }
}

struct Text(Number);

impl Display for Text {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self.0 {
            Number::Integer(value) => write!(f, "{value}"),
            Number::Decimal(f64::INFINITY) => f.write_str("+Inf"),
            Number::Decimal(f64::NEG_INFINITY) => f.write_str("-Inf"),
            Number::Decimal(value) => write!(f, "{value}"),
        }
    }
}

fn samples<'r, V>(
    description: &Description,
    series: &'r [Series<V>],
    value_of: impl Fn(&'r V) -> Value<'r>,
) -> Vec<Sample<'r>> {
    let sample = |series: &'r Series<V>| {
        let named = description.labels.iter().zip(&series.label_values);
        let mut labels: Vec<_> = named.map(|(name, value)| label(name, value)).collect();
        labels.sort();
        Sample { labels, value: value_of(&series.value) }
    };
    series.iter().map(sample).collect()
}

fn label(name: &str, value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('\n', "\\n").replace('"', "\\\"");
    format!("{}=\"{escaped}\"", with_underscores(name))
}

fn name_of(description: &Description, suffix: &str) -> String {
    let mut name = with_underscores(description.name);
    let unit = match description.unit {
        "s" => "_seconds",
        "By" => "_bytes",
        _ => "",
    };
    for ending in [unit, suffix] {
        if !name.ends_with(ending) {
            name.push_str(ending);
        }
    }

    name
}

fn with_underscores(name: &str) -> String {
    name.chars().map(|letter| if letter.is_ascii_alphanumeric() { letter } else { '_' }).collect()
}
