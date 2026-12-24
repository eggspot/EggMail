use std::path::PathBuf;
use std::process::ExitCode;

use eggmail_core::{AbortSignal, AbortSwitch};

use crate::arguments::{Arguments, InvalidArguments};
use crate::load::options::LoadOptions;
use crate::measure::{Bench, HeapCounter};
use crate::pipeline::{PipelineOptions, Traffic};
use crate::sink::SinkOptions;
use crate::steps::Group;
use crate::{Result, load, pipeline, sink, steps};

const WRONG_USE: u8 = 2;

const TOOLS_HELP: &str = "\
mta-tools: load generator and test sink (not for use against the public internet)

  mta-tools sink  [--port 2525] [--bind 127.0.0.1] [--tls] [--delay-ms 0] [--max-size-mb 25]
      An SMTP server that accepts and discards mail, with an optional delay per message (back-pressure) and optional
      STARTTLS with a self-signed certificate.

  mta-tools load  [--host 127.0.0.1] [--port 2525] [--connections 16] [--messages 100000] [--size 2048] [--rcpt 1]
                  [--pipelining] [--starttls | --implicit-tls] [--auth user:password] [--duration-s 0]
                  [--server-pid N] [--label TEXT] [--json FILE]
      Connections that each send their next message as soon as the server accepted the last one. Reports accepted
      messages/s, MB/s and the latency from MAIL FROM to the final reply.

      For soak runs (docs/soak.md):
        --persist --duration-s N     reconnect through server outages
        --rate R                     R messages per second in total
        --size-mix 1024:55,8192:30   message sizes in bytes with weights
        --from ADDRESS               envelope and header sender (load@bench.test)
        --rcpt-domain a.test,b.test  recipient domains, used in turn (dest.test)
        --id-prefix soak             Message-ID <soak.000000000042@sender-domain>
        --seq-start N                number of the first message
        --ack-log FILE               one line per accepted message: number, bytes, reply
        --stats-jsonl FILE           counters and recent latencies every --stats-interval-s (10)
        --io-timeout-s N             give up on a server that does not answer for so long
";

const BENCH_HELP: &str = "\
mta-bench: measures EggMail (docs/benchmarks.md); mta-bench-allocations is the same and also counts heap use

  steps     [--groups protocol,submission,delivery,storage,mailboxes] [--only TEXT] [--json FILE]
      Time (and heap use) per call of the single steps mail goes through. PostgreSQL is measured when
      EGGMAIL_BENCH_POSTGRES names an empty database.

  pipeline  [--backend sqlite|postgres] [--sync off|normal|full] [--history full|statsonly] [--content true|false]
            [--phase ingest|delivery|both] [--messages 50000] [--connections 32] [--size 2048] [--rcpt 1]
            [--tls true|false] [--idle 2] [--label TEXT] [--json FILE]
      The real server in this process, mta-tools load as the client and a discarding sink as the destination.
      Phases: ingest never delivers, delivery starts to deliver once everything is accepted, both does both at once.
      PostgreSQL needs EGGMAIL_BENCH_POSTGRES, the connection string of an empty database. EGGMAIL_BENCH_TOOLS names
      the load generator when it is not beside this program.

  smtp      [--messages 50000] [--connections 32] [--size 2048] [--json FILE]
      The SMTP server alone, in plain text and without storage.
";

pub async fn run_tools(arguments: Vec<String>) -> ExitCode {
    exit_code_of(tools(arguments).await)
}

pub async fn run_bench(arguments: Vec<String>, heap: HeapCounter) -> ExitCode {
    exit_code_of(bench(arguments, heap).await)
}

async fn tools(arguments: Vec<String>) -> Result<ExitCode> {
    let mut arguments = arguments.into_iter();
    let command = arguments.next();
    let mut options = match command.as_deref() {
        Some("sink" | "load") => Arguments::parse(arguments)?,
        command => return Ok(help(TOOLS_HELP, command)),
    };
    if command.as_deref() == Some("sink") {
        let sink_options = SinkOptions::read(&mut options)?;
        options.finish()?;
        sink::run(sink_options, stopped_by_the_keyboard()).await?;
        return Ok(ExitCode::SUCCESS);
    }

    let load_options = LoadOptions::read(&mut options)?;
    let json = options.text("json")?.map(PathBuf::from);
    options.finish()?;
    let is_judged_by_the_caller = load_options.reconnects_after_outages;
    let report = load::run(load_options, stopped_by_the_keyboard()).await?;
    show(&report, json)?;
    let is_clean = report.accepted > 0 && (report.failed == 0 || is_judged_by_the_caller);
    Ok(if is_clean { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

async fn bench(arguments: Vec<String>, heap: HeapCounter) -> Result<ExitCode> {
    let mut arguments = arguments.into_iter();
    let command = arguments.next();
    let mut options = match command.as_deref() {
        Some("steps" | "pipeline" | "smtp") => Arguments::parse(arguments)?,
        command => return Ok(help(BENCH_HELP, command)),
    };
    let json = options.text("json")?.map(PathBuf::from);
    match command.as_deref() {
        Some("steps") => {
            let groups = options.text("groups")?.map(|text| read_groups(&text)).transpose()?;
            let mut bench = Bench::new(heap, options.text("only")?);
            options.finish()?;
            steps::run(&mut bench, &groups.unwrap_or(Group::ALL.to_vec())).await?;
            if let Some(json) = json {
                bench.save(&json)?;
            }
        }
        Some("pipeline") => {
            let pipeline_options = PipelineOptions::read(&mut options)?;
            options.finish()?;
            show(&pipeline::run(pipeline_options, heap).await?, json)?;
        }
        _ => {
            let traffic = Traffic::read(&mut options)?;
            options.finish()?;
            show(&pipeline::run_smtp_server(traffic, &pipeline::load_generator()?, heap).await?, json)?;
        }
    }

    Ok(ExitCode::SUCCESS)
}

fn read_groups(text: &str) -> std::result::Result<Vec<Group>, InvalidArguments> {
    let group = |name: &str| Group::parse(name).ok_or_else(|| InvalidArguments::new(format!("no group '{name}'")));
    text.split(',').map(group).collect()
}

fn show(report: &impl serde::Serialize, file: Option<PathBuf>) -> Result<()> {
    let text = serde_json::to_string_pretty(report)?;
    println!("{text}");
    if let Some(file) = file {
        std::fs::write(file, text)?;
    }

    Ok(())
}

fn help(text: &str, command: Option<&str>) -> ExitCode {
    match command {
        Some("help" | "-h" | "--help") => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{text}");
            WRONG_USE.into()
        }
    }
}

fn exit_code_of(finished: Result<ExitCode>) -> ExitCode {
    finished.unwrap_or_else(|error| {
        eprintln!("{error}");
        if error.is::<InvalidArguments>() { WRONG_USE.into() } else { ExitCode::FAILURE }
    })
}

fn stopped_by_the_keyboard() -> AbortSignal {
    let switch = AbortSwitch::default();
    let signal = switch.signal();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            switch.abort();
        }

        std::future::pending::<()>().await;
    });
    signal
}
