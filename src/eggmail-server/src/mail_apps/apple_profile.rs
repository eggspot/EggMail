use aws_lc_rs::digest::{SHA256, digest};
use eggmail_core::ids;
use eggmail_storage::records::Mailbox;
use eggmail_tls::signed_data;
use uuid::{Builder, Uuid};

use super::escaped;
use crate::settings::mail_clients::MailServers;
use crate::tls::served_certificates::ServedCertificate;

pub fn profile_of(mailbox: &Mailbox, servers: &MailServers, imap_port: u16) -> String {
    let (address, host) = (escaped(&mailbox.address), escaped(&servers.host));
    let name = if mailbox.display_name.is_empty() { address.clone() } else { escaped(&mailbox.display_name) };
    let identifier = format!("{}.mailbox.{}", reversed(&servers.host), ids::compact(mailbox.id));
    let submission_port = servers.submission_port;
    let (account_id, profile_id) = (written(mailbox.id), written(profile_id_of(mailbox.id)));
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
  </array>
  <key>PayloadDescription</key>
  <string>Sets up {address} in the Mail app. It asks for an app password while it is installed.</string>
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

fn reversed(host: &str) -> String {
    host.rsplit('.').collect::<Vec<_>>().join(".")
}

fn profile_id_of(mailbox_id: Uuid) -> Uuid {
    let digest = digest(&SHA256, mailbox_id.as_bytes());
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest.as_ref()[..16]);
    Builder::from_random_bytes(bytes).into_uuid()
}

fn written(id: Uuid) -> String {
    id.hyphenated().to_string().to_uppercase()
}
