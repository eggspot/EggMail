use bytes::Bytes;
use eggmail_core::ids;
use eggmail_storage::records::MailboxPermission;
use serde::Serialize;

use crate::api::answers::{self, Answer};
use crate::api::call::Call;
use crate::api::downloads::Download;
use crate::api::errors::ApiError;
use crate::domains::records::WebService;
use crate::mail_apps::apple_profile;
use crate::settings::mail_clients::MailServers;

const APPLE_PROFILE: &str = "application/x-apple-aspen-config";
const TLS_FROM_THE_START: &str = "tls";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClientSettingsAnswer {
    address: String,
    user_name: String,
    imap: Option<MailServerAnswer>,
    smtp: MailServerAnswer,
}

#[derive(Serialize)]
struct MailServerAnswer {
    host: String,
    port: u16,
    security: &'static str,
}

impl MailServerAnswer {
    fn at(host: &str, port: u16) -> Self {
        Self { host: host.to_owned(), port, security: TLS_FROM_THE_START }
    }
}

fn servers_of(call: &Call) -> Result<MailServers, ApiError> {
    MailServers::of_settings(call.api.settings()).ok_or_else(|| {
        let detail = "Mail apps cannot be set up: the server has no public host name (MailClients:Hostname or \
                      Hostname).";
        ApiError::conflict(detail).reason("no_mail_host")
    })
}

pub async fn show(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let MailServers { host, imap_port, submission_port } = servers_of(&call)?;
    answers::ok(&ClientSettingsAnswer {
        user_name: open.mailbox.address.clone(),
        address: open.mailbox.address,
        imap: imap_port.map(|port| MailServerAnswer::at(&host, port)),
        smtp: MailServerAnswer::at(&host, submission_port),
    })
}

pub async fn download_profile(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let servers = servers_of(&call)?;
    let Some(imap_port) = servers.imap_port else {
        let detail = "Mail apps cannot read mail here: IMAP is turned off on this server.";
        return Err(ApiError::conflict(detail).reason("imap_disabled"));
    };
    let origin = call.api.settings().dashboard.public_origin();
    let web = origin.as_deref().and_then(WebService::of_origin);
    let profile = apple_profile::profile_of(&open.mailbox, &servers, imap_port, web.as_ref());
    let certificate = call.api.certificates.select(Some(&servers.host));
    let signed = certificate.and_then(|certificate| apple_profile::signed(profile.as_bytes(), &certificate));
    let download = Download {
        content: signed.map_or_else(|| Bytes::from(profile), Bytes::from),
        content_type: APPLE_PROFILE,
        file_name: format!("mail-{}.mobileconfig", ids::compact(open.mailbox.id)),
        original_content_type: None,
    };
    download.into_answer()
}
