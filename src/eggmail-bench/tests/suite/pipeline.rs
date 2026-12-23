use std::path::PathBuf;

use eggmail_bench::measure::without_heap_counter;
use eggmail_bench::pipeline::{Phase, PipelineOptions, Traffic, run, run_smtp_server};
use serde_json::{Value, json};

const TRAFFIC: Traffic = Traffic { messages: 40, connections: 4, size: 2048, recipients: 2 };

fn load_generator() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mta-tools"))
}

async fn report_of(options: PipelineOptions) -> Value {
    let phase = options.phase;
    let report = run(options, without_heap_counter).await;
    let report = report.unwrap_or_else(|error| panic!("the pipeline runs with {phase:?}: {error}"));
    serde_json::to_value(report).expect("JSON")
}

#[tokio::test(flavor = "multi_thread")]
async fn every_phase_measures_every_message() {
    for (phase, offers_tls) in [(Phase::Both, true), (Phase::Delivery, false), (Phase::Ingest, false)] {
        let options = PipelineOptions {
            phase,
            offers_tls,
            traffic: TRAFFIC,
            ..PipelineOptions::with_load_generator(load_generator())
        };
        let report = report_of(options).await;
        assert_eq!(report["Ingest"]["Accepted"], json!(40), "{phase:?}");
        let delivered = if phase == Phase::Ingest { Value::Null } else { json!(80) };
        assert_eq!(report["EndToEnd"]["DeliveredRecipients"], delivered, "{phase:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_report_has_the_names_the_scripts_read() {
    let options = PipelineOptions { traffic: TRAFFIC, ..PipelineOptions::with_load_generator(load_generator()) };
    let report = report_of(options).await;
    assert_eq!(report["Backend"], json!("sqlite"));
    assert_eq!(report["SqliteSync"], json!("Off"));
    assert_eq!(report["History"], json!("Full"));
    for (name, value) in [("Messages", 40), ("Connections", 4), ("SizeBytes", 2048)] {
        assert_eq!(report[name], json!(value), "{name}");
    }

    for name in ["ProcessorCount", "OS", "Runtime"] {
        assert!(!report["Machine"][name].is_null(), "Machine.{name}");
    }

    for name in ["MessagesPerSecond", "ServerAllocatedBytesPerMessage", "ServerCpuMsPer1000Messages"] {
        assert!(report["Ingest"].get(name).is_some(), "Ingest.{name}");
    }

    assert!(report["Ingest"]["LatencyMs"]["P50"].is_number());
    assert!(report["Ingest"]["LatencyMs"]["P99"].is_number());
    assert!(report["EndToEnd"]["RecipientsPerSecond"].is_number());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_smtp_server_is_measured_alone() {
    let ingest = run_smtp_server(TRAFFIC, &load_generator(), without_heap_counter).await;
    assert_eq!(ingest.unwrap_or_else(|error| panic!("the server runs: {error}")).accepted, 40);
}
