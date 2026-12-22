use std::io::Write as _;
use std::sync::Arc;

use eggmail_core::clock::{Clock as _, SystemClock};
use eggmail_dns::DnsResolver;
use eggmail_policy::RecordsCheck;

use super::offline_storage::OfflineStorage;
use super::options::take_word;
use super::{Console, Exit, Outcome, Refusal, load_settings};
use crate::dns_client;
use crate::domains::checker::{CheckedRecord, DomainCheck, DomainChecker, RecordStatus};
use crate::domains::records::{ExpectedRecord, RecordOptions};
use crate::domains::{dkim_keys, names, zone_file};
use crate::settings::layers::SettingInputs;

const USAGE: &str = "Usage: mta domains records DOMAIN | mta domains check DOMAIN   (the usual configuration options \
                     follow, for example --Sqlite:DataDirectory=/data)";
const WHEN_IN_USE: &str = "Stop the server first, or read the records in the dashboard or with GET \
                           /api/v1/domains/{id}/records.";

pub async fn run(
    mut inputs: SettingInputs,
    console: &mut Console<'_>,
    dns: Option<Arc<dyn DnsResolver>>,
) -> Outcome {
    let verb = take_word(&mut inputs.arguments, &["records", "check"]);
    let (Some(verb), Some(argument)) = (verb, take_only_domain(&mut inputs.arguments)) else {
        return Err(Refusal::usage(USAGE));
    };
    let name = names::normalize(&argument)
        .ok_or_else(|| Refusal::usage(format!("'{argument}' is not a valid domain name.")))?;
    let opened = OfflineStorage::open(load_settings(&inputs)?, WHEN_IN_USE).await?;
    let opened = opened.with_stored_settings(&inputs).await?;
    let records = planned_records(&opened, &name).await;
    opened.storage.close().await;
    let records = records?;
    if verb == "records" {
        let _ = write!(console.output, "{}", zone_file::report(&name, &records));
        return Ok(Exit::Success);
    }

    let dns: Arc<dyn DnsResolver> = match dns {
        Some(dns) => dns,
        None => Arc::new(dns_client::create(&opened.loaded.settings.dns, Arc::new(SystemClock))?),
    };
    let check = DomainChecker::new(dns, Arc::new(SystemClock)).check(&records).await;
    check.records.iter().for_each(|record| describe(record, console));
    console.say(conclusion(&name, &check));
    Ok(if check.outcome == RecordsCheck::AllCorrect { Exit::Success } else { Exit::Failed })
}

fn take_only_domain(arguments: &mut Vec<String>) -> Option<String> {
    let mut domains = Vec::new();
    let mut settings = Vec::new();
    let mut remaining = std::mem::take(arguments).into_iter().peekable();
    while let Some(argument) = remaining.next() {
        if !argument.starts_with("--") {
            domains.push(argument);
            continue;
        }

        let value = if argument.contains('=') { None } else { remaining.next_if(|next| !next.starts_with("--")) };
        settings.push(argument);
        settings.extend(value);
    }

    *arguments = settings;
    domains.pop().filter(|_| domains.is_empty())
}

async fn planned_records(opened: &OfflineStorage, name: &str) -> Outcome<Vec<ExpectedRecord>> {
    let config = &opened.storage.config;
    let domain = config.find_domain(name).await?.ok_or_else(|| {
        Refusal::failed(format!(
            "{name} is not registered. Add it in the dashboard, with POST /api/v1/domains, or list it in \
             Domains:Bootstrap (Domains__Bootstrap)."
        ))
    })?;
    let keys = config.dkim_keys(domain.id).await?;
    let options = RecordOptions::of_settings(&opened.loaded.settings);
    Ok(dkim_keys::plan_records(&domain, &keys, SystemClock.now(), &options, false))
}

fn describe(CheckedRecord { expected, finding }: &CheckedRecord, console: &mut Console<'_>) {
    let need = if expected.is_required { "required" } else { "recommended" };
    console.say(format_args!(
        "{:<9} {:<13} {need:<11} {} {}",
        finding.status.name().to_uppercase(),
        expected.purpose.label(),
        expected.value.type_name(),
        expected.host
    ));
    if !matches!(finding.status, RecordStatus::Correct | RecordStatus::Pending) {
        console.say(format_args!("          expected: {}", expected.value));
        console.say(format_args!("          found:    {}", finding.found.as_deref().unwrap_or("(nothing)")));
    }
}

fn conclusion(name: &str, check: &DomainCheck) -> String {
    match check.outcome {
        RecordsCheck::AllCorrect => format!(
            "{name}: every required record is published; the domain can send once the server has verified it."
        ),
        RecordsCheck::DnsTemporaryFailure => format!("{name}: DNS did not answer; try again."),
        RecordsCheck::NotCorrect => {
            format!("{name}: {}.", check.problem.as_deref().unwrap_or("a required record is not correct"))
        }
    }
}
