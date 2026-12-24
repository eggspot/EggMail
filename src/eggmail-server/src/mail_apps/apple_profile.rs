use aws_lc_rs::digest::{SHA256, digest};
use eggmail_core::ids;
use eggmail_storage::records::Mailbox;
use eggmail_tls::signed_data;
use uuid::{Builder, Uuid};

use super::escaped;
use crate::domains::records::WebService;
use crate::settings::mail_clients::MailServers;
use crate::tls::served_certificates::ServedCertificate;

pub fn profile_of(mailbox: &Mailbox, servers: &MailServers, imap_port: u16, web: Option<&WebService>) -> String {
    let (address, host) = (escaped(&mailbox.address), escaped(&servers.host));
    let name = if mailbox.display_name.is_empty() { address.clone() } else { escaped(&mailbox.display_name) };
    let identifier = format!("{}.mailbox.{}", reversed(&servers.host), ids::compact(mailbox.id));
    let submission_port = servers.submission_port;
    let (account_id, profile_id) = (written(mailbox.id), written(derived_id(mailbox.id, "")));
    let others = web.map(|web| collection_accounts(mailbox.id, &address, &identifier, web)).unwrap_or_default();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>PayloadContent</key>
  <array>
    <dict>
      <key>EmailAccountDescription</key>
      <string>{address}</string>
      <key>EmailAccountName</key>
      <string>{name}</string>
      <key>EmailAccountType</key>
      <string>EmailTypeIMAP</string>
      <key>EmailAddress</key>
      <string>{address}</string>
      <key>IncomingMailServerAuthentication</key>
      <string>EmailAuthPassword</string>
      <key>IncomingMailServerHostName</key>
      <string>{host}</string>
      <key>IncomingMailServerPortNumber</key>
      <integer>{imap_port}</integer>
      <key>IncomingMailServerUseSSL</key>
      <true/>
      <key>IncomingMailServerUsername</key>
      <string>{address}</string>
      <key>OutgoingMailServerAuthentication</key>
      <string>EmailAuthPassword</string>
      <key>OutgoingMailServerHostName</key>
      <string>{host}</string>
      <key>OutgoingMailServerPortNumber</key>
      <integer>{submission_port}</integer>
      <key>OutgoingMailServerUseSSL</key>
      <true/>
      <key>OutgoingMailServerUsername</key>
      <string>{address}</string>
      <key>OutgoingPasswordSameAsIncomingPassword</key>
      <true/>
      <key>PayloadDescription</key>
      <string>Mail of {address}</string>
      <key>PayloadDisplayName</key>
      <string>{address}</string>
      <key>PayloadIdentifier</key>
      <string>{identifier}.account</string>
      <key>PayloadType</key>
      <string>com.apple.mail.managed</string>
      <key>PayloadUUID</key>
      <string>{account_id}</string>
      <key>PayloadVersion</key>
      <integer>1</integer>
    </dict>
{others}  </array>
  <key>PayloadDescription</key>
  <string>Sets up {address} on this device. It asks for an app password while it is installed.</string>
  <key>PayloadDisplayName</key>
  <string>{address}</string>
  <key>PayloadIdentifier</key>
  <string>{identifier}</string>
  <key>PayloadOrganization</key>
  <string>{host}</string>
  <key>PayloadType</key>
  <string>Configuration</string>
  <key>PayloadUUID</key>
  <string>{profile_id}</string>
  <key>PayloadVersion</key>
  <integer>1</integer>
</dict>
</plist>
"#
    )
}

pub fn signed(profile: &[u8], certificate: &ServedCertificate) -> Option<Vec<u8>> {
    if certificate.is_self_signed() {
        return None;
    }

    signed_data(profile, certificate.key())
}

fn collection_accounts(mailbox_id: Uuid, address: &str, identifier: &str, web: &WebService) -> String {
    let (host, port) = (escaped(&web.host), web.port);
    let account = |prefix: &str, kind: &str, part: &str| {
        let id = written(derived_id(mailbox_id, part));
        format!(
            r#"    <dict>
      <key>{prefix}AccountDescription</key>
      <string>{address}</string>
      <key>{prefix}HostName</key>
      <string>{host}</string>
      <key>{prefix}Port</key>
      <integer>{port}</integer>
      <key>{prefix}UseSSL</key>
      <true/>
      <key>{prefix}Username</key>
      <string>{address}</string>
      <key>PayloadDisplayName</key>
      <string>{address}</string>
      <key>PayloadIdentifier</key>
      <string>{identifier}.{part}</string>
      <key>PayloadType</key>
      <string>{kind}</string>
      <key>PayloadUUID</key>
      <string>{id}</string>
      <key>PayloadVersion</key>
      <integer>1</integer>
    </dict>
"#
        )
    };
    let calendars = account("CalDAV", "com.apple.caldav.account", "calendars");
    calendars + &account("CardDAV", "com.apple.carddav.account", "contacts")
}

fn reversed(host: &str) -> String {
    host.rsplit('.').collect::<Vec<_>>().join(".")
}

fn derived_id(mailbox_id: Uuid, part: &str) -> Uuid {
    let digest = digest(&SHA256, &[mailbox_id.as_bytes(), part.as_bytes()].concat());
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest.as_ref()[..16]);
    Builder::from_random_bytes(bytes).into_uuid()
}

fn written(id: Uuid) -> String {
    id.hyphenated().to_string().to_uppercase()
}
