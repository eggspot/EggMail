use std::time::Duration;

use eggmail_observability::OtlpTransport;

use super::problems::Problems;
use super::reader::SettingsReader;
use super::tls::web_url;
use super::values::named_values;

named_values!(OtlpTransport { "Grpc" => Self::Grpc, "HttpProtobuf" => Self::HttpProtobuf });

#[derive(Debug, Clone)]
pub struct ObservabilitySettings {
    pub otlp_endpoint: Option<String>,
    pub otlp_transport: OtlpTransport,
    pub trace_sample_ratio: f64,
    pub metrics_endpoint_enabled: bool,
    pub queue_sample_interval: Option<Duration>,
}

impl ObservabilitySettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        let sample_seconds: u64 = reader.value("Observability:QueueSampleSeconds", 15);
        Self {
            otlp_endpoint: reader.optional("Observability:OtlpEndpoint"),
            otlp_transport: reader.value("Observability:OtlpProtocol", OtlpTransport::Grpc),
            trace_sample_ratio: reader.value("Observability:TraceSampleRatio", 0.1),
            metrics_endpoint_enabled: reader.value("Observability:MetricsEndpointEnabled", true),
            queue_sample_interval: (sample_seconds > 0).then(|| Duration::from_secs(sample_seconds)),
        }
    }

    pub(super) fn check(&self, problems: &mut Problems) {
        problems.add_unless(
            self.otlp_endpoint.as_deref().is_none_or(|endpoint| web_url(endpoint).is_some()),
            "Observability:OtlpEndpoint must be an http or https URL (for example http://collector:4317).",
        );
        problems.add_unless(
            (0.0..=1.0).contains(&self.trace_sample_ratio),
            "Observability:TraceSampleRatio must be between 0 and 1.",
        );
        problems.add_unless(
            self.queue_sample_interval.is_none_or(|interval| interval <= Duration::from_hours(1)),
            "Observability:QueueSampleSeconds must be between 0 (gauges off) and 3600.",
        );
    }
}
