use std::net::TcpListener;
use std::path::Path;
use std::time::Duration;

use eggmail_bench::load::options::{Amount, Encryption, LoadOptions, StatisticsOptions, WeightedSize};
use eggmail_bench::load::{LoadReport, run};
use eggmail_bench::sink::{Sink, SinkOptions};
use eggmail_core::AbortSwitch;
use serde_json::Value;
use tokio::time::sleep;

fn sink(options: &SinkOptions) -> Sink {
    Sink::start(options).unwrap_or_else(|error| panic!("the sink starts: {error}"))
}

fn messages_to(port: u16, messages: u64) -> LoadOptions {
    LoadOptions { port, connections: 4, amount: Amount::Messages(messages), ..LoadOptions::default() }
}

async fn report_of(options: LoadOptions) -> LoadReport {
    let switch = AbortSwitch::default();
    run(options, switch.signal()).await.unwrap_or_else(|error| panic!("the load runs: {error}"))
}

fn lines_of(file: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(file).expect("the file is written");
    text.lines().map(str::to_owned).collect()
}

#[tokio::test]
async fn every_message_arrives_with_every_way_of_sending() {
    let ways = [
        (Encryption::None, false),
        (Encryption::None, true),
        (Encryption::StartTls, false),
        (Encryption::StartTls, true),
    ];
    for (encryption, pipelining) in ways {
        let sink = sink(&SinkOptions { offers_tls: true, ..SinkOptions::default() });
        let options = LoadOptions { encryption, pipelining, recipients: 3, ..messages_to(sink.address().port(), 60) };
        let report = report_of(options).await;
        assert_eq!((report.accepted, report.failed), (60, 0), "{encryption:?}, pipelining {pipelining}");
        assert_eq!((sink.messages(), sink.recipients()), (60, 180), "{encryption:?}, pipelining {pipelining}");
        assert!(report.latency_ms.p50 <= report.latency_ms.p99 && report.latency_ms.p99 <= report.latency_ms.max);
        sink.stop().await;
    }
}

#[tokio::test]
async fn a_server_that_limits_a_session_still_gets_every_message() {
    let sink = sink(&SinkOptions { max_messages_per_session: 5, ..SinkOptions::default() });
    let report = report_of(messages_to(sink.address().port(), 60)).await;
    assert_eq!((report.accepted, report.failed), (60, 0));
    assert!(report.session_limit_closes >= 8, "{report:?}");
    assert_eq!(sink.messages(), 60);
}

#[tokio::test]
async fn nobody_answering_ends_the_run() {
    let unused = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let port = unused.local_addr().expect("its address").port();
    drop(unused);
    let report = report_of(messages_to(port, 10)).await;
    assert_eq!(report.accepted, 0);
    assert_eq!(report.connect_errors, report.failed);
    assert!(report.failed > 0);
}

#[tokio::test]
async fn a_persistent_run_goes_on_after_an_outage() {
    let first = sink(&SinkOptions::default());
    let port = first.address().port();
    let options = LoadOptions {
        amount: Amount::Duration(Duration::from_secs(4)),
        messages_per_second: Some(200.0),
        reconnects_after_outages: true,
        ..messages_to(port, 0)
    };
    let load = tokio::spawn(report_of(options));
    sleep(Duration::from_millis(500)).await;
    let before = first.messages();
    first.stop().await;
    sleep(Duration::from_millis(300)).await;
    let second = sink(&SinkOptions { port, ..SinkOptions::default() });
    let report = load.await.expect("the load ends");
    assert!(before > 0 && second.messages() > 0, "{before} and {}", second.messages());
    assert!(report.connect_errors > 0, "{report:?}");
    assert!(report.accepted <= 850, "the rate is kept: {report:?}");
}

#[tokio::test]
async fn accepted_messages_and_statistics_are_logged() {
    let directory = tempfile::tempdir().expect("a temporary folder");
    let (acknowledged, statistics) = (directory.path().join("ack.log"), directory.path().join("stats.jsonl"));
    let sink = sink(&SinkOptions::default());
    let options = LoadOptions {
        sizes: vec![WeightedSize { bytes: 400, weight: 1 }, WeightedSize { bytes: 4000, weight: 1 }],
        id_prefix: Some("soak".to_owned()),
        first_sequence: 1000,
        ack_log: Some(acknowledged.clone()),
        statistics: Some(StatisticsOptions { file: statistics.clone(), interval: Duration::from_secs(60) }),
        ..messages_to(sink.address().port(), 80)
    };
    report_of(options).await;
    let mut sequences = Vec::new();
    let mut sizes = Vec::new();
    for line in lines_of(&acknowledged) {
        let parts: Vec<&str> = line.split('\t').collect();
        let [sequence, bytes, reply] = parts[..] else { panic!("{line}") };
        sequences.push(sequence.parse::<u64>().expect("a number"));
        sizes.push(bytes.parse::<usize>().expect("a size"));
        assert!(reply.starts_with("250"), "{line}");
    }

    sequences.sort_unstable();
    assert_eq!(sequences, (1000..1080).collect::<Vec<u64>>());
    assert!(sizes.iter().any(|size| *size <= 400) && sizes.iter().any(|size| *size > 3000), "{sizes:?}");
    let last: Value = serde_json::from_str(lines_of(&statistics).last().expect("a line")).expect("JSON");
    assert_eq!((&last["accepted"], &last["final"]), (&Value::from(80), &Value::from(true)));
    assert_eq!(last["interval_accepted"], Value::from(80));
}

#[tokio::test]
async fn options_that_make_no_sense_are_refused() {
    let unusable = [
        LoadOptions { connections: 0, ..LoadOptions::default() },
        LoadOptions { recipients: 0, ..LoadOptions::default() },
        LoadOptions { sizes: vec![WeightedSize { bytes: 199, weight: 1 }], ..LoadOptions::default() },
        LoadOptions { recipient_domains: Vec::new(), ..LoadOptions::default() },
        LoadOptions { sender: "nobody".to_owned(), ..LoadOptions::default() },
        LoadOptions { messages_per_second: Some(-1.0), ..LoadOptions::default() },
        LoadOptions { reconnects_after_outages: true, ..LoadOptions::default() },
        LoadOptions { ack_log: Some("ack.log".into()), ..LoadOptions::default() },
    ];
    for options in unusable {
        let switch = AbortSwitch::default();
        assert!(run(options.clone(), switch.signal()).await.is_err(), "{options:?}");
    }
}
