use std::sync::Arc;

use eggmail_core::clock::{Clock as _, SystemClock};
use eggmail_gateway::client::GatewayError;
use eggmail_http_client::HttpClient;
use eggmail_storage::records::{Domain, DomainStatus, GatewayConnection};

use super::agent_server::http_client;
use super::connect::{gateway_at, secrets_of};
use super::offline_storage::OfflineStorage;
use super::options::take_only_argument;
use super::{Console, Exit, Outcome, Refusal, STOP_THE_SERVER, load_settings};
use crate::domains::dkim_keys;
use crate::gateway_connections::client_of;
use crate::settings::layers::SettingInputs;

const USAGE: &str = "Usage: mta disconnect URL   (the usual configuration options may follow, for example \
                     --Sqlite:DataDirectory=/data)";

pub async fn run(mut inputs: SettingInputs, console: &mut Console<'_>) -> Outcome {
    let server = take_only_argument(&mut inputs.arguments).ok_or_else(|| Refusal::usage(USAGE))?;
    end(&inputs, &server, http_client()?, console).await?;
    Ok(Exit::Success)
}

pub async fn end(
    inputs: &SettingInputs,
    server: &str,
    http: HttpClient,
    console: &mut Console<'_>,
) -> Outcome<()> {
    let server = gateway_at(server)?;
    let opened = OfflineStorage::open(load_settings(inputs)?, STOP_THE_SERVER).await?;
    let done = disconnect(&opened, &server, http, console).await;
    opened.storage.close().await;
    done
}

async fn disconnect(
    opened: &OfflineStorage,
    server: &str,
    http: HttpClient,
    console: &mut Console<'_>,
) -> Outcome<()> {
    let config = &opened.storage.config;
    let connections = config.gateway_connections().await?;
    let connection = connections.into_iter().find(|connection| connection.url == server);
    let connection =
        connection.ok_or_else(|| Refusal::failed(format!("This server is not connected to {server}.")))?;
    let secrets = secrets_of(opened).await?;
    match client_of(&connection, &*secrets, http)?.unlink().await {
        Ok(()) | Err(GatewayError::SecretRefused) => {}
        Err(error) => console.say(format_args!("{error} Remove this server there yourself, in the webmail.")),
    }

    if let Some(domain) = config.domain(connection.domain_id).await? {
        let now = SystemClock.now();
        if !connection.is_shared && config.dkim_keys(domain.id).await?.is_empty() {
            let selector = dkim_keys::next_selector(&[], now);
            let key = dkim_keys::create(domain.id, selector, Arc::clone(&secrets), now, true).await?;
            config.add_dkim_key(&key).await?;
        }

        let on_its_own = Domain { status: DomainStatus::Pending, next_check_at: Some(now), ..domain };
        config.upsert_domain(&on_its_own).await?;
    }

    config.delete_gateway_connection(connection.id).await?;
    console.say(farewell(&connection));
    Ok(())
}

fn farewell(connection: &GatewayConnection) -> String {
    let GatewayConnection { url, address, .. } = connection;
    let consequence = if connection.is_shared {
        "The address stays reserved for you there. The mail you have stays here."
    } else {
        "To receive and send without the gateway, publish the records that 'mta domains records' prints."
    };
    format!("This server is no longer connected to {url}: no mail for {address} comes any more. {consequence}")
}
