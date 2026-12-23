use std::net::SocketAddr;

use eggmail_smtp_protocol::Reply;
use eggmail_testkit::RawSmtpClient;

use crate::runtime_rig::{SUBMITTER_PASSWORD, sign_in_command};

#[derive(Debug)]
pub(crate) enum Attempt {
    Acknowledged,
    Refused(Reply),
    CutOff { may_have_arrived: bool },
}

const CUT_OFF_EARLY: Attempt = Attempt::CutOff { may_have_arrived: false };

pub(crate) async fn ask(client: &mut RawSmtpClient, line: &str) -> Option<Reply> {
    client.try_send(format!("{line}\r\n").as_bytes()).await.ok()?;
    client.read_reply().await
}

async fn is_told(client: &mut RawSmtpClient, line: &str, code: u16) -> bool {
    ask(client, line).await.is_some_and(|reply| reply.code() == code)
}

pub(crate) async fn try_to_connect(address: SocketAddr) -> Option<RawSmtpClient> {
    let mut client = RawSmtpClient::try_connect(address).await.ok()?;
    let is_welcome = client.read_reply().await?.code() == 220 && is_told(&mut client, "EHLO client.test", 250).await;
    is_welcome.then_some(client)
}

pub(crate) async fn try_to_sign_in(address: SocketAddr) -> Option<RawSmtpClient> {
    let mut client = try_to_connect(address).await?;
    if !is_told(&mut client, "STARTTLS", 220).await || client.start_tls().await.is_err() {
        return None;
    }

    let is_signed_in = is_told(&mut client, "EHLO client.test", 250).await
        && is_told(&mut client, &sign_in_command(SUBMITTER_PASSWORD), 235).await;
    is_signed_in.then_some(client)
}

pub(crate) async fn attempt(
    client: &mut RawSmtpClient,
    sender: &str,
    recipients: &[&str],
    message: &str,
) -> Attempt {
    let mut commands = vec![format!("MAIL FROM:<{sender}>")];
    commands.extend(recipients.iter().map(|recipient| format!("RCPT TO:<{recipient}>")));
    commands.push("DATA".to_owned());
    for command in commands {
        match ask(client, &command).await {
            None => return CUT_OFF_EARLY,
            Some(reply) if reply.code() >= 400 => return Attempt::Refused(reply),
            Some(_) => {}
        }
    }

    match ask(client, &format!("{message}.")).await {
        None => Attempt::CutOff { may_have_arrived: true },
        Some(reply) if reply.code() == 250 => Attempt::Acknowledged,
        Some(reply) => Attempt::Refused(reply),
    }
}
