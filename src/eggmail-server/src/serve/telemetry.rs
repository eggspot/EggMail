use std::sync::Arc;

use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::message_trace::MessageTracer;
use eggmail_core::Clock;
use eggmail_http_client::Url;
use eggmail_observability::otlp::parse_pairs;
use eggmail_observability::{LogFanOut, MetricCatalog, OtlpExporter, OtlpOptions};
use rustls::RootCertStore;

use crate::commands::{Outcome, Refusal};
use crate::settings::layers::Environment;
use crate::settings::observability::ObservabilitySettings;

const HEADERS_VARIABLE: &str = "OTEL_EXPORTER_OTLP_HEADERS";
const RESOURCE_VARIABLE: &str = "OTEL_RESOURCE_ATTRIBUTES";

pub(super) struct Telemetry {
    pub(super) log: Arc<dyn MtaLog>,
    pub(super) tracer: MessageTracer,
    exporter: Option<OtlpExporter>,
}

impl Telemetry {
    pub(super) fn start(
        settings: &ObservabilitySettings,
        environment: &Environment,
        trusted_roots: &RootCertStore,
        clock: Arc<dyn Clock>,
        console: Arc<dyn MtaLog>,
    ) -> Outcome<Self> {
        let Some(endpoint) = &settings.otlp_endpoint else {
            return Ok(Self { log: console, tracer: MessageTracer::disabled(), exporter: None });
        };
        let endpoint = Url::parse(endpoint.trim())
            .map_err(|error| Refusal::bad_settings([format!("Observability:OtlpEndpoint: {error}")]))?;
        let pairs = |variable| environment.get(variable).map(|text| parse_pairs(text)).unwrap_or_default();
        let options = OtlpOptions {
            headers: pairs(HEADERS_VARIABLE),
            resource_attributes: pairs(RESOURCE_VARIABLE),
            ..OtlpOptions::new(endpoint, settings.otlp_transport)
        };
        let exporter = OtlpExporter::start(options, trusted_roots, clock, Arc::clone(&console))
            .map_err(|error| Refusal::bad_settings([error]))?;
        Ok(Self {
            log: Arc::new(LogFanOut::new(vec![console, exporter.log(LogLevel::Information)])),
            tracer: MessageTracer::new(exporter.span_sink(), settings.trace_sample_ratio),
            exporter: Some(exporter),
        })
    }

    pub(super) fn export_metrics(&self, catalog: &Arc<MetricCatalog>) {
        if let Some(exporter) = &self.exporter {
            exporter.export_metrics(Arc::clone(catalog));
        }
    }

    pub(super) async fn stop(&self) {
        if let Some(exporter) = &self.exporter {
            exporter.stop().await;
        }
    }
}
