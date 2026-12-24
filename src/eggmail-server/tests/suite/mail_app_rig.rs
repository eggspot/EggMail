use std::ops::Deref;

use eggmail_core::ids;
use eggmail_server::security::app_passwords;
use eggmail_smtp_protocol::{PlainCredentials, Reply};
use eggmail_storage::records::{
    AppPassword, DashboardRole, DashboardUser, MailFlags, MailFolderRole, MailMessage, Mailbox, MailboxMember,
    MailboxPermission,
};
use eggmail_testkit::{RawImapClient, RawSmtpClient};

use crate::runtime_rig::{ServerRig, World};
use crate::stores::{START, TestStore};

pub(crate) const ANNA: &str = "anna@example.org";
pub(crate) const SALES: &str = "sales@example.org";

pub(crate) struct MailAppRig {
    pub(crate) server: ServerRig,
    pub(crate) anna: Mailbox,
    pub(crate) password: String,
}

impl Deref for MailAppRig {
    type Target = ServerRig;

    fn deref(&self) -> &ServerRig {
        &self.server
    }
}

impl TestStore {
    pub(crate) async fn add_app_password(&self, user: &DashboardUser) -> String {
        let generated = app_passwords::generate();
        let password = AppPassword {
            id: ids::new_id(),
            user_id: user.id,
            name: "Phone".to_owned(),
            password_hash: generated.digest,
            created_at: self.now(),
            last_used_at: None,
        };
        self.config.add_app_password(&password).await.expect("the app password is saved");
        generated.text
    }

    pub(crate) async fn permit(&self, user: &DashboardUser, mailbox: &Mailbox, permission: MailboxPermission) {
        let member = MailboxMember { mailbox_id: mailbox.id, user_id: user.id, permission, created_at: START };
        self.config.set_mailbox_member(&member).await.expect("the member is saved");
    }

    pub(crate) async fn revoke_app_passwords(&self, name: &str) {
        let user = self.user(name).await;
        for password in self.config.app_passwords(user.id).await.expect("the app passwords are readable") {
            assert!(self.config.delete_app_password(user.id, password.id).await.expect("the password is deleted"));
        }
    }
}

impl MailAppRig {
    pub(crate) async fn start(store: TestStore) -> Self {
        Self::start_with(store, &[]).await
    }

    pub(crate) async fn start_with(store: TestStore, settings: &[(&str, &str)]) -> Self {
        let world = World::new(store).await.with_settings(settings);
        let anna = world.open_mailbox(&world.acme, ANNA, &[SALES]).await;
        world.mail.ensure_mailbox(anna.tenant_id, anna.id, world.now()).await.expect("the folders are created");
        let user = world.add_user("anna", DashboardRole::Member, Some(&world.acme)).await;
        world.permit(&user, &anna, MailboxPermission::Send).await;
        let password = world.add_app_password(&user).await;
        Self { server: world.start().await, anna, password }
    }

    pub(crate) async fn password_of_member(&self, name: &str, permission: MailboxPermission) -> String {
        let user = self.add_user(name, DashboardRole::Member, Some(&self.acme)).await;
        self.permit(&user, &self.anna, permission).await;
        self.add_app_password(&user).await
    }

    pub(crate) async fn open_app(&self) -> RawImapClient {
        RawImapClient::signed_in(self.imap_address(), ANNA, &self.password).await
    }

    pub(crate) async fn app_in(&self, folder: &str) -> RawImapClient {
        let mut app = self.open_app().await;
        app.ok(&format!("SELECT \"{folder}\"")).await;
        app
    }

    pub(crate) async fn try_to_submit_as(&self, user_name: &str, password: &str) -> (RawSmtpClient, Reply) {
        let mut client = self.connect("submission").await;
        client.command("STARTTLS", 220).await;
        client.start_tls().await.expect("an encrypted connection");
        client.ehlo().await;
        let credentials = PlainCredentials {
            authorization_id: String::new(),
            user_name: user_name.to_owned(),
            password: password.to_owned(),
        };
        client.send(&format!("AUTH PLAIN {}\r\n", credentials.initial_response())).await;
        let reply = client.read_reply().await.expect("a reply");
        (client, reply)
    }

    pub(crate) async fn submitting(&self) -> RawSmtpClient {
        let (client, reply) = self.try_to_submit_as(ANNA, &self.password).await;
        assert_eq!(reply.code(), 235, "{reply}");
        client
    }

    pub(crate) async fn received(&self, subject: &str) -> MailMessage {
        self.add_mail(&self.anna, MailFolderRole::Inbox, MailFlags::NONE, &letter(subject)).await
    }

    pub(crate) async fn mail(&self, role: MailFolderRole) -> Vec<MailMessage> {
        self.mail_in(&self.anna, role).await
    }
}

pub(crate) fn letter(subject: &str) -> String {
    let id = subject.replace(' ', "-");
    format!(
        "From: Lan <lan@customer.example>\r\nTo: {ANNA}\r\nSubject: {subject}\r\n\
         Message-ID: <{id}@customer.example>\r\n\r\nabout {subject}\r\n"
    )
}

pub(crate) fn number_after(lines: &[String], name: &str) -> u64 {
    let rest = lines.iter().find_map(|line| line.split_once(name)).expect("the number is told").1;
    let digits: String = rest.trim_start().chars().take_while(char::is_ascii_digit).collect();
    digits.parse().expect("a number")
}
