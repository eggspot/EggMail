use std::sync::Arc;
use std::time::Duration;

use eggmail_core::ids;
use eggmail_core::secrets::SecretProtector;
use eggmail_gateway::held_mail::HeldMail;
use eggmail_gateway::links::HandlingReport;
use eggmail_server::gateway::{Gateway, GatewayServices, Settled};
use eggmail_server::ingest::Wake;
use eggmail_server::security::api_keys::{self, KeyKind};
use eggmail_server::settings::gateway::GatewaySettings;
use eggmail_server::stored_bodies::StoredBodies;
use eggmail_smtp_server::MailGate;
use eggmail_storage::records::{
    DashboardRole, DashboardUser, GatewayLink, GatewayLinkApproval, GatewayLinkRequest, Tenant,
};

use crate::stores::{MINUTE, TestStore};

pub(crate) const GATEWAY_HOST: &str = "mail.egg.test";
pub(crate) const GATEWAY_SITE: &str = "https://mail.egg.test";
pub(crate) const GATEWAY_ON: [(&str, &str); 4] = [
    ("Gateway:Enabled", "true"),
    ("Inbound:Enabled", "true"),
    ("Dashboard:PublicUrl", GATEWAY_SITE),
    ("MailClients:Hostname", GATEWAY_HOST),
];

pub(crate) struct Linked {
    pub(crate) link: GatewayLink,
    pub(crate) secret: String,
}

pub(crate) fn gateway_on(
    store: &TestStore,
    settings: &GatewaySettings,
    secrets: Arc<dyn SecretProtector>,
    mail_gate: MailGate,
    wake_delivery: Wake,
) -> Arc<Gateway> {
    let services = GatewayServices {
        storage: Arc::clone(&store.storage),
        secrets,
        bodies: StoredBodies::default(),
        mail_gate,
        clock: store.clock.clone(),
        log: store.log.clone(),
        wake_delivery,
        host_name: "egg.test".to_owned(),
    };
    Arc::new(Gateway::new(services, settings.clone()))
}

impl TestStore {
    pub(crate) async fn link_a_server(&self, tenant: &Tenant, address: &str, is_shared: bool) -> Linked {
        let owner = self.add_user(&format!("owner of {address}"), DashboardRole::Tenant, Some(tenant)).await;
        let (_, domain_name) = address.rsplit_once('@').expect("an address");
        let domain = self.config.find_domain(domain_name).await.expect("the domains are readable");
        let secret = api_keys::generate(KeyKind::LinkedServer);
        let now = self.now();
        let request = GatewayLinkRequest {
            secret_hash: secret.digest.clone(),
            code: ids::compact(ids::new_id()),
            name: "Laptop".to_owned(),
            asked_from: "203.0.113.50".to_owned(),
            created_at: now,
            expires_at: now + MINUTE,
        };
        let link = GatewayLink {
            id: ids::new_id_at(now),
            tenant_id: tenant.id,
            user_id: owner.id,
            domain_id: domain.expect("the domain exists").id,
            is_shared,
            name: request.name.clone(),
            secret_hash: secret.digest,
            send_day: 0,
            send_count: 0,
            created_at: now,
            last_connected_at: now,
        };
        self.config.add_gateway_link_request(&request).await.expect("the request is saved");
        let approval = self.config.approve_gateway_link(&link, address, 5).await;
        assert_eq!(approval.expect("the approval is answered"), GatewayLinkApproval::Linked);
        Linked { link, secret: secret.token }
    }

    pub(crate) async fn end_link(&self, linked: &Linked) {
        assert!(self.config.delete_gateway_link(linked.link.id).await.expect("the link can be ended"));
    }

    pub(crate) async fn disable_owner_of(&self, linked: &Linked) {
        let owner = self.config.dashboard_user(linked.link.user_id).await.expect("the users are readable");
        let disabled = DashboardUser { enabled: false, ..owner.expect("the owner exists") };
        self.config.upsert_dashboard_user(&disabled).await.expect("the user is saved");
    }
}

pub(crate) async fn handed_over(gateway: &Gateway, linked: &Linked) -> Option<HeldMail> {
    let content = gateway.next_mail(&linked.link, Duration::ZERO).await.expect("the held mail is readable");
    content.map(|content| HeldMail::parse(&content).expect("a held message"))
}

pub(crate) async fn settled(
    gateway: &Gateway,
    linked: &Linked,
    message: &HeldMail,
    report: HandlingReport,
) -> Settled {
    let server = gateway.sign_in(&linked.secret).await.expect("the links are readable");
    let server = server.expect("the server is linked");
    gateway.settle(&server, message.envelope.id, &report).await.expect("the report is answered")
}
