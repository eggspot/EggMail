mod authentication;
mod messages;
mod names_and_tokens;
mod network;
mod smtp;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::fs;
use std::path::PathBuf;

use eggmail_fuzz_targets::corpus::{regressions, seeds};
use serde_json::Value;

macro_rules! test_recorded_answers {
    ($($test:ident: $name:literal => $answer:path,)*) => {
        mod a_saved_input_gets_the_answer_of_the_earlier_server {
            use super::*;

            $(#[test] fn $test() { assert_same_answers($name, $answer); })*
        }
    };
}

test_recorded_answers! {
    auth_headers: "auth-headers" => authentication::headers,
    dkim: "dkim" => authentication::dkim,
    dmarc_aggregate: "dmarc-aggregate" => authentication::aggregate_report,
    dns_message: "dns-message" => network::dns_message,
    dsn_arf: "dsn-arf" => messages::inbound_report,
    eightbit_downgrade: "eightbit-downgrade" => messages::downgrade,
    message_builder: "message-builder" => messages::built,
    mime: "mime" => messages::mime,
    mta_sts: "mta-sts" => network::mta_sts,
    smtp_client: "smtp-client" => smtp::client,
    smtp_protocol: "smtp-protocol" => smtp::protocol,
    smtp_session: "smtp-session" => smtp::session,
    spf: "spf" => authentication::spf,
    tls_rpt: "tls-rpt" => network::tls_reporting,
    verp: "verp" => names_and_tokens::bounce_address,
}

fn recorded(name: &str) -> Value {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/answers");
    let text = fs::read_to_string(folder.join(format!("{name}.json"))).expect("recorded answers");
    serde_json::from_str(&text).expect("recorded answers in JSON")
}

fn saved_inputs(target: &str) -> BTreeMap<String, Vec<u8>> {
    let corpus = seeds(target).into_iter().map(|file| (format!("corpus/{}", file.name), file.content));
    let regressions = regressions(target).into_iter().map(|file| (format!("regressions/{}", file.name), file.content));
    corpus.chain(regressions).collect()
}

fn assert_same_answers(target: &str, answer: fn(&[u8]) -> Value) {
    let inputs = saved_inputs(target);
    let answers = recorded(target);
    let answers = answers.as_array().expect("a list of answers");
    assert!(!answers.is_empty(), "nothing is recorded for {target}");
    let mut differences = Vec::new();
    for recorded in answers {
        let file = recorded["file"].as_str().expect("a file name");
        let input = inputs.get(file).unwrap_or_else(|| panic!("{file} has a recorded answer but is gone"));
        add_differences(file, &recorded["answer"], &answer(input), &mut differences);
    }

    assert_no_differences(&differences);
}

fn assert_no_differences(differences: &[String]) {
    assert!(differences.is_empty(), "{} differences\n{}", differences.len(), differences.join("\n"));
}

fn add_differences(place: &str, recorded: &Value, actual: &Value, differences: &mut Vec<String>) {
    match (recorded, actual) {
        (Value::Object(recorded), Value::Object(actual)) => {
            let names: BTreeSet<&String> = recorded.keys().chain(actual.keys()).collect();
            for name in names {
                let [recorded, actual] = [recorded, actual].map(|fields| fields.get(name).unwrap_or(&Value::Null));
                add_differences(&format!("{place} {name}"), recorded, actual, differences);
            }
        }
        (Value::Array(recorded), Value::Array(actual)) if recorded.len() == actual.len() => {
            for (index, (recorded, actual)) in recorded.iter().zip(actual).enumerate() {
                add_differences(&format!("{place}[{index}]"), recorded, actual, differences);
            }
        }
        _ if recorded == actual => {}
        _ => differences.push(format!("{place}: recorded {recorded}, now {actual}")),
    }
}

fn name_of(value: impl Debug) -> String {
    format!("{value:?}")
}
