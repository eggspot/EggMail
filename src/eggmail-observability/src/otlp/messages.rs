use std::collections::BTreeMap;

use eggmail_core::LogLevel;
use eggmail_core::message_trace::{FinishedSpan, SOURCE_NAME, SpanKind, SpanStatus, TagValue};
use eggmail_core::metrics::{Description, Distribution, Series};
use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
use opentelemetry_proto::tonic::collector::metrics::v1::ExportMetricsServiceRequest;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::any_value::Value;
use opentelemetry_proto::tonic::common::v1::{AnyValue, InstrumentationScope, KeyValue};
use opentelemetry_proto::tonic::logs::v1::{self as logs, ResourceLogs, ScopeLogs, SeverityNumber};
use opentelemetry_proto::tonic::metrics::v1::metric::Data;
use opentelemetry_proto::tonic::metrics::v1::number_data_point::Value as PointValue;
use opentelemetry_proto::tonic::metrics::v1::{
    AggregationTemporality, Gauge, Histogram, HistogramDataPoint, Metric, NumberDataPoint, ResourceMetrics,
    ScopeMetrics, Sum,
};
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::status::StatusCode;
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span, Status, span};
use time::OffsetDateTime;
use uuid::Uuid;

use super::options::OtlpOptions;
use crate::console_log::{CATEGORY_PREFIX, level_name};
use crate::metric_catalog::{MetricReading, Number, Readings};

const METRICS_SCOPE: &str = "Mta";
const SAMPLED: u32 = 1;

#[derive(Clone)]
pub(crate) enum Export {
    Traces(ExportTraceServiceRequest),
    Logs(ExportLogsServiceRequest),
    Metrics(ExportMetricsServiceRequest),
}

pub(crate) struct LogRecord {
    pub(crate) at: OffsetDateTime,
    pub(crate) level: LogLevel,
    pub(crate) source: String,
    pub(crate) message: String,
    pub(crate) error: Option<String>,
}

pub(crate) struct Origin {
    resource: Resource,
}

impl Origin {
    pub(crate) fn new(options: &OtlpOptions, instance_id: Uuid) -> Self {
        let mut attributes: BTreeMap<&str, String> =
            options.resource_attributes.iter().map(|(name, value)| (name.as_str(), value.clone())).collect();
        attributes.insert("service.name", options.service_name.clone());
        attributes.insert("service.version", options.service_version.clone());
        attributes.entry("service.instance.id").or_insert_with(|| instance_id.to_string());
        let attributes = attributes.into_iter().map(|(name, value)| text(name, &value)).collect();
        Self { resource: Resource { attributes, ..Resource::default() } }
    }

    pub(crate) fn traces(&self, spans: Vec<FinishedSpan>) -> Export {
        let scope_spans = ScopeSpans {
            scope: Some(scope(SOURCE_NAME)),
            spans: spans.into_iter().map(span_message).collect(),
            ..ScopeSpans::default()
        };
        let resource_spans = ResourceSpans {
            resource: Some(self.resource.clone()),
            scope_spans: vec![scope_spans],
            ..ResourceSpans::default()
        };
        Export::Traces(ExportTraceServiceRequest { resource_spans: vec![resource_spans] })
    }

    pub(crate) fn logs(&self, records: Vec<LogRecord>) -> Export {
        let mut by_source = BTreeMap::<String, Vec<logs::LogRecord>>::new();
        for record in records {
            let message = log_message(&record);
            by_source.entry(record.source).or_default().push(message);
        }

        let of_source = |(source, log_records)| ScopeLogs {
            scope: Some(scope(&format!("{CATEGORY_PREFIX}{source}"))),
            log_records,
            ..ScopeLogs::default()
        };
        let resource_logs = ResourceLogs {
            resource: Some(self.resource.clone()),
            scope_logs: by_source.into_iter().map(of_source).collect(),
            ..ResourceLogs::default()
        };
        Export::Logs(ExportLogsServiceRequest { resource_logs: vec![resource_logs] })
    }

    pub(crate) fn metrics(&self, readings: &[MetricReading], since: OffsetDateTime, now: OffsetDateTime) -> Export {
        let period = Period { start: nanoseconds(since), end: nanoseconds(now) };
        let scope_metrics = ScopeMetrics {
            scope: Some(scope(METRICS_SCOPE)),
            metrics: readings.iter().map(|reading| period.metric(reading)).collect(),
            ..ScopeMetrics::default()
        };
        let resource_metrics = ResourceMetrics {
            resource: Some(self.resource.clone()),
            scope_metrics: vec![scope_metrics],
            ..ResourceMetrics::default()
        };
        Export::Metrics(ExportMetricsServiceRequest { resource_metrics: vec![resource_metrics] })
    }
}

struct Period {
    start: u64,
    end: u64,
}

impl Period {
    fn metric(&self, reading: &MetricReading) -> Metric {
        let MetricReading { description, readings } = reading;
        let cumulative = i32::from(AggregationTemporality::Cumulative);
        let data = match readings {
            Readings::Counter(series) => Data::Sum(Sum {
                data_points: series.iter().map(|series| self.number(description, series)).collect(),
                aggregation_temporality: cumulative,
                is_monotonic: true,
            }),
            Readings::Gauge(series) => Data::Gauge(Gauge {
                data_points: series.iter().map(|series| self.number(description, series)).collect(),
            }),
            Readings::Histogram(series) => Data::Histogram(Histogram {
                data_points: series.iter().map(|series| self.distribution(description, series)).collect(),
                aggregation_temporality: cumulative,
            }),
        };
        Metric {
            name: description.name.to_owned(),
            description: description.help.to_owned(),
            unit: description.unit.to_owned(),
            data: Some(data),
            ..Metric::default()
        }
    }

    fn number(&self, description: &Description, series: &Series<Number>) -> NumberDataPoint {
        NumberDataPoint {
            attributes: labels(description, &series.label_values),
            start_time_unix_nano: self.start,
            time_unix_nano: self.end,
            value: Some(match series.value {
                Number::Integer(value) => PointValue::AsInt(value),
                Number::Decimal(value) => PointValue::AsDouble(value),
            }),
            ..NumberDataPoint::default()
        }
    }

    fn distribution(&self, description: &Description, series: &Series<Distribution>) -> HistogramDataPoint {
        let distribution = &series.value;
        HistogramDataPoint {
            attributes: labels(description, &series.label_values),
            start_time_unix_nano: self.start,
            time_unix_nano: self.end,
            count: distribution.total(),
            sum: Some(distribution.sum),
            bucket_counts: distribution.counts.clone(),
            explicit_bounds: distribution.bounds.to_vec(),
            ..HistogramDataPoint::default()
        }
    }
}

fn span_message(finished: FinishedSpan) -> Span {
    let kind = match finished.kind {
        SpanKind::Internal => span::SpanKind::Internal,
        SpanKind::Server => span::SpanKind::Server,
        SpanKind::Client => span::SpanKind::Client,
        SpanKind::Producer => span::SpanKind::Producer,
        SpanKind::Consumer => span::SpanKind::Consumer,
    };
    let status = match finished.status {
        SpanStatus::Unset => None,
        SpanStatus::Ok => Some(Status { code: StatusCode::Ok.into(), message: String::new() }),
        SpanStatus::Error(message) => Some(Status { code: StatusCode::Error.into(), message }),
    };
    Span {
        trace_id: finished.trace_id.to_vec(),
        span_id: finished.span_id.to_vec(),
        parent_span_id: finished.parent_span_id.map(Vec::from).unwrap_or_default(),
        flags: SAMPLED,
        name: finished.name.to_owned(),
        kind: kind.into(),
        start_time_unix_nano: nanoseconds(finished.started),
        end_time_unix_nano: nanoseconds(finished.ended),
        attributes: finished.tags.into_iter().map(|(name, value)| attribute(name, value_of(value))).collect(),
        status,
        ..Span::default()
    }
}

fn log_message(record: &LogRecord) -> logs::LogRecord {
    let severity = match record.level {
        LogLevel::Trace => SeverityNumber::Trace,
        LogLevel::Debug => SeverityNumber::Debug,
        LogLevel::Information => SeverityNumber::Info,
        LogLevel::Warning => SeverityNumber::Warn,
        LogLevel::Error => SeverityNumber::Error,
    };
    logs::LogRecord {
        time_unix_nano: nanoseconds(record.at),
        observed_time_unix_nano: nanoseconds(record.at),
        severity_number: severity.into(),
        severity_text: level_name(record.level).to_owned(),
        body: Some(AnyValue { value: Some(Value::StringValue(record.message.clone())) }),
        attributes: record.error.iter().map(|error| text("exception.message", error)).collect(),
        ..logs::LogRecord::default()
    }
}

fn scope(name: &str) -> InstrumentationScope {
    InstrumentationScope { name: name.to_owned(), ..InstrumentationScope::default() }
}

fn labels(description: &Description, values: &[String]) -> Vec<KeyValue> {
    description.labels.iter().zip(values).map(|(name, value)| text(name, value)).collect()
}

fn text(name: &str, value: &str) -> KeyValue {
    attribute(name, Value::StringValue(value.to_owned()))
}

fn attribute(name: &str, value: Value) -> KeyValue {
    KeyValue { key: name.to_owned(), value: Some(AnyValue { value: Some(value) }), ..KeyValue::default() }
}

fn value_of(tag: TagValue) -> Value {
    match tag {
        TagValue::Text(value) => Value::StringValue(value),
        TagValue::Integer(value) => Value::IntValue(value),
        TagValue::Boolean(value) => Value::BoolValue(value),
    }
}

fn nanoseconds(at: OffsetDateTime) -> u64 {
    u64::try_from(at.unix_timestamp_nanos()).unwrap_or(0)
}
