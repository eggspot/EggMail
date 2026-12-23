use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eggmail_core::message_trace::{SUBMIT_SPAN, SpanKind, SpanStatus};
use eggmail_core::metrics::{Counter, Histogram, Instrument};
use eggmail_core::{LogLevel, MessageTracer, MtaLog, NullLog, SystemClock, ids};
use eggmail_http_client::Url;
use eggmail_observability::otlp::parse_pairs;
use eggmail_observability::{MetricCatalog, OtlpExporter, OtlpOptions, OtlpSetupError, OtlpTransport};
use eggmail_testkit::{LoopbackHttp, ReceivedCall, RecordedLog, http_response};
use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
use opentelemetry_proto::tonic::collector::metrics::v1::ExportMetricsServiceRequest;
use opentelemetry_proto::tonic::collector::trace::v1::trace_service_server::{TraceService, TraceServiceServer};
use opentelemetry_proto::tonic::collector::trace::v1::{ExportTraceServiceRequest, ExportTraceServiceResponse};
use opentelemetry_proto::tonic::common::v1::any_value::Value;
use opentelemetry_proto::tonic::common::v1::{AnyValue, KeyValue};
use opentelemetry_proto::tonic::metrics::v1::metric::Data;
use opentelemetry_proto::tonic::metrics::v1::number_data_point::Value as PointValue;
use prost::Message;
use rustls::RootCertStore;
use tonic::transport::Server;
use tonic::transport::server::TcpIncoming;
use tonic::{Request, Response, Status};

const LONG: Duration = Duration::from_secs(3_600);

fn options(endpoint: &str, transport: OtlpTransport) -> OtlpOptions {
    let endpoint = Url::parse(endpoint).expect("a URL");
    OtlpOptions { batch_interval: LONG, metrics_interval: LONG, ..OtlpOptions::new(endpoint, transport) }
}

fn start(options: OtlpOptions, problems: Arc<dyn MtaLog>) -> OtlpExporter {
    let exporter = OtlpExporter::start(options, &RootCertStore::empty(), Arc::new(SystemClock), problems);
    exporter.expect("usable options")
}

fn over_http(collector: &LoopbackHttp) -> OtlpOptions {
    options(&collector.url("/otlp/"), OtlpTransport::HttpProtobuf)
}

fn only_call(collector: &LoopbackHttp) -> ReceivedCall {
    let mut calls = collector.calls();
    assert_eq!(calls.len(), 1, "{:?}", calls.iter().map(|call| &call.request_line).collect::<Vec<_>>());
    calls.remove(0)
}

fn text_of(attributes: &[KeyValue], name: &str) -> Option<String> {
    let attribute = attributes.iter().find(|attribute| attribute.key == name)?;
    match &attribute.value {
        Some(AnyValue { value: Some(Value::StringValue(text)) }) => Some(text.clone()),
        _ => None,
    }
}

#[tokio::test]
async fn a_span_arrives_in_the_trace_of_its_message() {
    let collector = LoopbackHttp::answering(http_response(200, "")).await;
    let headers = vec![("Authorization".to_owned(), "Basic abc".to_owned())];
    let resource_attributes =
        vec![("deployment.environment".to_owned(), "test".to_owned()), ("service.name".to_owned(), "x".to_owned())];
    let exporter = start(OtlpOptions { headers, resource_attributes, ..over_http(&collector) }, Arc::new(NullLog));
    let tracer = MessageTracer::new(exporter.span_sink(), 1.0);
    let message_id = ids::new_id();
    let mut span = tracer.start(SUBMIT_SPAN, message_id, SpanKind::Server).expect("a sampled message");
    span.set_tag("mta.smtp.code", 250_i64);
    span.set_status(SpanStatus::Error("5.1.1".to_owned()));
    drop(span);
    exporter.stop().await;

    let call = only_call(&collector);
    assert_eq!(call.request_line, "POST /otlp/v1/traces HTTP/1.1");
    assert_eq!(call.header("content-type"), Some("application/x-protobuf"));
    assert_eq!(call.header("authorization"), Some("Basic abc"));
    let request = ExportTraceServiceRequest::decode(call.body.as_slice()).expect("a trace export");
    let resource_spans = &request.resource_spans[0];
    let attributes = &resource_spans.resource.as_ref().expect("a resource").attributes;
    assert_eq!(text_of(attributes, "service.name").as_deref(), Some("eggmail"));
    assert_eq!(text_of(attributes, "deployment.environment").as_deref(), Some("test"));
    assert!(text_of(attributes, "service.instance.id").is_some());
    let span = &resource_spans.scope_spans[0].spans[0];
    assert_eq!(span.name, SUBMIT_SPAN);
    assert_eq!(span.trace_id, message_id.as_bytes());
    assert_eq!((span.span_id.len(), span.parent_span_id.len()), (8, 8));
    assert!(span.start_time_unix_nano > 0 && span.end_time_unix_nano >= span.start_time_unix_nano);
    let status = span.status.as_ref().expect("a status");
    assert_eq!((status.code, status.message.as_str()), (2, "5.1.1"));
    let code = span.attributes.iter().find(|attribute| attribute.key == "mta.smtp.code").expect("the tag");
    assert_eq!(code.value, Some(AnyValue { value: Some(Value::IntValue(250)) }));
}

#[tokio::test]
async fn log_records_arrive_with_their_source_level_and_error() {
    let collector = LoopbackHttp::answering(http_response(200, "")).await;
    let exporter = start(over_http(&collector), Arc::new(NullLog));
    let log = exporter.log(LogLevel::Information);
    assert!(!log.is_enabled(LogLevel::Debug));
    log.write(LogLevel::Debug, "delivery", "not exported", None);
    log.write(LogLevel::Warning, "delivery", "queue sample failed", Some(&io::Error::other("no storage")));
    log.write(LogLevel::Error, "smtp", "the very last record", None);
    exporter.stop().await;

    let call = only_call(&collector);
    assert_eq!(call.request_line, "POST /otlp/v1/logs HTTP/1.1");
    let request = ExportLogsServiceRequest::decode(call.body.as_slice()).expect("a log export");
    let scopes = &request.resource_logs[0].scope_logs;
    let names: Vec<_> = scopes.iter().map(|logs| logs.scope.as_ref().expect("a scope").name.as_str()).collect();
    assert_eq!(names, ["Mta.delivery", "Mta.smtp"]);
    let record = &scopes[0].log_records[0];
    assert_eq!((record.severity_number, record.severity_text.as_str()), (13, "Warning"));
    let body = AnyValue { value: Some(Value::StringValue("queue sample failed".to_owned())) };
    assert_eq!(record.body, Some(body));
    assert_eq!(text_of(&record.attributes, "exception.message").as_deref(), Some("no storage"));
    assert_eq!(scopes.iter().map(|logs| logs.log_records.len()).collect::<Vec<_>>(), [1, 1]);
}

#[tokio::test]
async fn metrics_arrive_as_totals_since_the_start() {
    static SENT: Counter = Counter::labeled("mta.test.otlp.sent", "{message}", "Sent", &["route"]);
    static TIME: Histogram = Histogram::of_seconds("mta.test.otlp.time", "Time", &[]);
    SENT.add_for(&["direct"], 3);
    TIME.record(0.3);
    let collector = LoopbackHttp::answering(http_response(200, "")).await;
    let exporter = start(over_http(&collector), Arc::new(NullLog));
    let instruments = [Instrument::Counter(&SENT), Instrument::Histogram(&TIME)];
    exporter.export_metrics(Arc::new(MetricCatalog::default().with_instruments(&instruments)));
    exporter.stop().await;

    let call = only_call(&collector);
    assert_eq!(call.request_line, "POST /otlp/v1/metrics HTTP/1.1");
    let request = ExportMetricsServiceRequest::decode(call.body.as_slice()).expect("a metric export");
    let metrics = &request.resource_metrics[0].scope_metrics[0].metrics;
    let sent = metrics.iter().find(|metric| metric.name == "mta.test.otlp.sent").expect("the counter");
    let Some(Data::Sum(sum)) = &sent.data else {
        panic!("a counter is a sum");
    };
    assert!(sum.is_monotonic);
    assert_eq!((sent.unit.as_str(), sum.aggregation_temporality), ("{message}", 2));
    assert_eq!(sum.data_points[0].value, Some(PointValue::AsInt(3)));
    assert_eq!(text_of(&sum.data_points[0].attributes, "route").as_deref(), Some("direct"));
    let time = metrics.iter().find(|metric| metric.name == "mta.test.otlp.time").expect("the histogram");
    let Some(Data::Histogram(histogram)) = &time.data else {
        panic!("a histogram stays one");
    };
    let point = &histogram.data_points[0];
    assert_eq!((point.count, point.sum), (1, Some(0.3)));
    assert_eq!(point.bucket_counts.len(), point.explicit_bounds.len() + 1);
}

type KeyedRequest = (Option<String>, ExportTraceServiceRequest);

#[derive(Clone, Default)]
struct Collector(Arc<Mutex<Vec<KeyedRequest>>>);

#[tonic::async_trait]
impl TraceService for Collector {
    async fn export(
        &self,
        request: Request<ExportTraceServiceRequest>,
    ) -> Result<Response<ExportTraceServiceResponse>, Status> {
        let key = request.metadata().get("x-api-key").and_then(|key| key.to_str().ok()).map(str::to_owned);
        self.0.lock().expect("a writable list").push((key, request.into_inner()));
        Ok(Response::new(ExportTraceServiceResponse::default()))
    }
}

#[tokio::test]
async fn spans_can_be_exported_over_grpc() {
    let incoming = TcpIncoming::bind(([127, 0, 0, 1], 0).into()).expect("a free port");
    let address = incoming.local_addr().expect("a bound address");
    let collector = Collector::default();
    let service = TraceServiceServer::new(collector.clone());
    let server = tokio::spawn(Server::builder().serve_with_incoming(service, incoming));
    let headers = vec![("X-Api-Key".to_owned(), "k1".to_owned())];
    let endpoint = options(&format!("http://{address}"), OtlpTransport::Grpc);
    let exporter = start(OtlpOptions { headers, ..endpoint }, Arc::new(NullLog));
    let message_id = ids::new_id();
    drop(MessageTracer::new(exporter.span_sink(), 1.0).start(SUBMIT_SPAN, message_id, SpanKind::Server));
    exporter.stop().await;
    server.abort();

    let received = collector.0.lock().expect("a readable list").clone();
    assert_eq!(received.len(), 1);
    let (key, request) = &received[0];
    assert_eq!(key.as_deref(), Some("k1"));
    assert_eq!(request.resource_spans[0].scope_spans[0].spans[0].trace_id, message_id.as_bytes());
}

#[tokio::test]
async fn an_export_is_repeated_only_after_a_temporary_refusal_and_the_problem_is_logged_once() {
    for (status, attempts) in [(503, 2), (400, 1)] {
        let refusals = Mutex::new(1);
        let collector = LoopbackHttp::answering_with(move |_| {
            let mut refusals = refusals.lock().expect("a counter");
            let is_refused = *refusals > 0;
            *refusals -= i32::from(is_refused);
            Some(http_response(if is_refused { status } else { 200 }, ""))
        })
        .await;
        let problems = Arc::new(RecordedLog::default());
        let batch_interval = Duration::from_millis(10);
        let exporter = start(OtlpOptions { batch_interval, ..over_http(&collector) }, problems.clone());
        exporter.log(LogLevel::Information).write(LogLevel::Information, "test", "first", None);
        until(|| collector.call_count() == attempts).await;
        exporter.log(LogLevel::Information).write(LogLevel::Information, "test", "second", None);
        until(|| collector.call_count() == attempts + 1).await;
        exporter.stop().await;
        let levels: Vec<_> = problems.entries().into_iter().map(|entry| entry.level).collect();
        assert_eq!(levels, [LogLevel::Warning, LogLevel::Information], "{status}");
    }
}

#[tokio::test]
async fn stopping_does_not_wait_for_a_collector_that_never_answers() {
    let collector = LoopbackHttp::answering_with(|_| None).await;
    let stop_timeout = Duration::from_millis(200);
    let exporter = start(OtlpOptions { stop_timeout, ..over_http(&collector) }, Arc::new(NullLog));
    exporter.log(LogLevel::Information).write(LogLevel::Information, "test", "lost", None);
    tokio::time::timeout(Duration::from_secs(10), exporter.stop()).await.expect("it stops in time");
}

#[tokio::test]
async fn a_header_that_cannot_be_sent_is_refused_at_the_start() {
    for transport in [OtlpTransport::Grpc, OtlpTransport::HttpProtobuf] {
        for (name, value) in [("bad name", "x"), ("x-key", "a\nb")] {
            let headers = vec![(name.to_owned(), value.to_owned())];
            let options = OtlpOptions { headers, ..options("http://127.0.0.1:1", transport) };
            let exporter =
                OtlpExporter::start(options, &RootCertStore::empty(), Arc::new(SystemClock), Arc::new(NullLog));
            let error = exporter.err().expect("a refusal");
            assert!(matches!(&error, OtlpSetupError::InvalidHeader(refused) if refused == name));
        }
    }
}

#[test]
fn pairs_are_read_as_the_environment_variables_of_opentelemetry_write_them() {
    let cases: [(&str, &[(&str, &str)]); 6] = [
        ("", &[]),
        ("api-key=secret", &[("api-key", "secret")]),
        (" a = 1 , b=2=3 ", &[("a", "1"), ("b", "2=3")]),
        ("Authorization=Basic%20YTpi", &[("Authorization", "Basic YTpi")]),
        ("a=100%,b=%zz,c=%4", &[("a", "100%"), ("b", "%zz"), ("c", "%4")]),
        ("novalue,=x,name=Gr%C3%BC%C3%9Fe", &[("name", "Grüße")]),
    ];
    for (text, expected) in cases {
        let pairs = parse_pairs(text);
        let pairs: Vec<_> = pairs.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect();
        assert_eq!(pairs, expected, "{text}");
    }
}

async fn until(is_met: impl Fn() -> bool) {
    for _ in 0..1_500 {
        if is_met() {
            return;
        }

        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    panic!("it never happened");
}
