use std::slice;

use eggmail_core::ids;
use eggmail_storage::records::{
    AdminApiKey, AgentConnection, AgentRecipientRule, AgentSendMode, DailyUsage, DashboardRole, DashboardUserRemoval,
    DomainBytes, DomainRemoval, EndedAgentConnections, GatewayConnection, GatewayLink, GatewayLinkApproval,
    GatewayLinkRequest, MailImport, MailImportProgress, MailImportSource, MailImportState, Mailbox, MailboxMember,
    MailboxPermission, MailboxQuery, MailboxSignature, MailboxStatus, OAuthClient, OAuthCode, RelayRoute, UsageLevel,
    UsageQuery, UsageSnapshot, UserAccessToken,
};
use eggmail_storage::{StorageErrorKind, StorageOptions, instants};
use uuid::Uuid;

use crate::configuration::{add_domain, domain, route};
use crate::harness::{DAY, HOUR, MINUTE, START, TENANT_A, TENANT_B, TestStore, only, together};
use crate::users::add_user;

const SHOP: Uuid = Uuid::from_u128(0x01);
const BLOG: Uuid = Uuid::from_u128(0x02);
const FIRST: Uuid = Uuid::from_u128(0x11);
const SECOND: Uuid = Uuid::from_u128(0x12);

fn a_day_of_usage(day: i64) -> Vec<UsageSnapshot> {
    let of = |tenant_id, domain_id, mailbox_id, (mailbox_bytes, inbound_bytes, history_bytes)| UsageSnapshot {
        day,
        tenant_id,
        domain_id,
        mailbox_id,
        mailbox_bytes,
        inbound_bytes,
        history_bytes,
        message_count: 1,
    };
    vec![
        of(TENANT_A, SHOP, Uuid::nil(), (0, 5, 7)),
        of(TENANT_A, SHOP, FIRST, (1, 0, 0)),
        of(TENANT_A, SHOP, SECOND, (10, 0, 0)),
        of(TENANT_A, BLOG, FIRST, (100, 0, 0)),
        of(TENANT_B, Uuid::nil(), Uuid::nil(), (0, 0, 9)),
    ]
}

pub(crate) fn mailbox(address: &str) -> Mailbox {
    Mailbox {
        id: ids::new_id(),
        tenant_id: TENANT_A,
        domain_id: Uuid::nil(),
        address: address.to_owned(),
        display_name: "Someone".to_owned(),
        status: MailboxStatus::Active,
        quota_bytes: None,
        daily_send_limit: None,
        external_id: None,
        created_at: START,
        deleted_at: None,
    }
}

pub(crate) fn signature(mailbox_id: Uuid) -> MailboxSignature {
    MailboxSignature {
        mailbox_id,
        html: "<p>Anna<br>Café Nắng</p>".to_owned(),
        on_new_mail: true,
        on_replies: false,
        changed_at: START,
    }
}

pub(crate) async fn add_mailbox(store: &TestStore, address: &str, aliases: &[&str]) -> Mailbox {
    let aliases: Vec<String> = aliases.iter().map(|alias| (*alias).to_owned()).collect();
    let mailbox = mailbox(address);
    store.config.add_mailbox(&mailbox, &aliases, &[]).await.expect("the mailbox is added");
    store.config.mailbox(mailbox.id).await.expect("readable").expect("the mailbox is stored")
}

async fn addresses(store: &TestStore, mailbox_id: Uuid) -> Vec<String> {
    let addresses = store.config.mailbox_addresses(mailbox_id).await.expect("the addresses are readable");
    addresses.into_iter().map(|address| address.address).collect()
}

async fn owner_of(store: &TestStore, address: &str) -> Option<Uuid> {
    store.config.mailbox_by_address(address).await.expect("the address is looked up").map(|mailbox| mailbox.id)
}

pub(crate) fn connection(user_id: Uuid, name: &str) -> AgentConnection {
    AgentConnection {
        id: ids::new_id(),
        user_id,
        name: name.to_owned(),
        mailbox_ids: vec![ids::new_id(), ids::new_id()],
        can_draft: true,
        can_organize: false,
        send_mode: AgentSendMode::WithApproval,
        recipient_rule: AgentRecipientRule::List,
        recipients: vec!["a@example.org".to_owned()],
        daily_send_limit: 20,
        client_id: Some("client-1".to_owned()),
        key_hash: Some(vec![1; 32]),
        refresh_token_hash: Some(vec![2; 32]),
        previous_refresh_token_hash: None,
        refresh_token_rotated_at: Some(START),
        refresh_secret: Some(vec![9; 32]),
        send_day: 0,
        send_count: 0,
        created_at: START,
        last_used_at: None,
        revoked_at: None,
    }
}

fn code(connection_id: Uuid, number: u8) -> OAuthCode {
    OAuthCode {
        code_hash: vec![number; 32],
        agent_connection_id: connection_id,
        client_id: "client-1".to_owned(),
        redirect_uri: "http://127.0.0.1/callback".to_owned(),
        code_challenge: "challenge".to_owned(),
        resource: "https://mail.example.com/mcp".to_owned(),
        expires_at: START + MINUTE,
    }
}

pub(crate) fn import(mailbox_id: Uuid) -> MailImport {
    MailImport {
        id: ids::new_id(),
        mailbox_id,
        user_id: ids::new_id(),
        source: MailImportSource::Imap,
        state: MailImportState::Pending,
        source_name: "imap.example.net".to_owned(),
        connection_protected: Some(vec![7, 7]),
        progress_json: "{}".to_owned(),
        total_messages: 0,
        copied_messages: 0,
        skipped_messages: 0,
        last_error: None,
        created_at: START,
        finished_at: None,
    }
}

fn progress(progress_json: &str, copied_messages: i64) -> MailImportProgress {
    MailImportProgress {
        progress_json: progress_json.to_owned(),
        total_messages: 10,
        copied_messages,
        skipped_messages: 1,
    }
}

pub(crate) fn gateway_link(user_id: Uuid) -> GatewayLink {
    GatewayLink {
        id: ids::new_id(),
        tenant_id: TENANT_A,
        user_id,
        domain_id: ids::new_id(),
        is_shared: true,
        name: "Laptop".to_owned(),
        secret_hash: vec![6; 32],
        send_day: 0,
        send_count: 0,
        created_at: START,
        last_connected_at: START,
    }
}

pub(crate) fn link_request(secret_hash: &[u8], code: &str) -> GatewayLinkRequest {
    GatewayLinkRequest {
        secret_hash: secret_hash.to_vec(),
        code: code.to_owned(),
        name: "Laptop".to_owned(),
        asked_from: "203.0.113.9".to_owned(),
        created_at: START,
        expires_at: START + 10 * MINUTE,
    }
}

pub(crate) fn gateway_connection(domain_id: Uuid) -> GatewayConnection {
    GatewayConnection {
        id: ids::new_id(),
        url: "https://mail.example.org".to_owned(),
        name: "Laptop".to_owned(),
        secret_protected: vec![8, 3],
        domain_id,
        is_shared: false,
        address: "laptop@example.net".to_owned(),
        created_at: START,
    }
}

impl TestStore {
    pub(crate) async fn link_server(&self, link: &GatewayLink, address: &str) -> GatewayLinkApproval {
        let request = link_request(&link.secret_hash, &ids::compact(ids::new_id()));
        self.config.add_gateway_link_request(&request).await.expect("the request is saved");
        self.config.approve_gateway_link(link, address, 5).await.expect("the approval is answered")
    }

    async fn linked_addresses(&self, link: &GatewayLink) -> Vec<String> {
        let addresses = self.config.gateway_addresses(Some(link.id)).await.expect("readable");
        addresses.into_iter().map(|address| address.address).collect()
    }
}

pub(crate) fn oauth_client(client_id: &str) -> OAuthClient {
    OAuthClient {
        client_id: client_id.to_owned(),
        name: "Assistant".to_owned(),
        redirect_uris: vec!["http://127.0.0.1/callback".to_owned()],
        created_at: START,
    }
}

pub(crate) fn admin_api_key() -> AdminApiKey {
    AdminApiKey {
        id: ids::new_id(),
        name: "provisioning".to_owned(),
        prefix: "ega_abc".to_owned(),
        key_hash: vec![3; 32],
        scopes: "tenants,domains".to_owned(),
        created_at: START,
        last_used_at: None,
        revoked_at: None,
    }
}

on_every_store! {
    async fn a_mailbox_is_found_by_every_address_of_it(store) {
        let domain = add_domain(&store, "example.com", TENANT_A).await;
        add_domain(&store, "example.net", TENANT_A).await;
        let anna = add_mailbox(&store, "Anna@Example.com", &["hello@example.com", "Anna@example.net"]).await;
        assert_eq!((anna.address.as_str(), anna.domain_id), ("anna@example.com", domain.id));
        assert_eq!(addresses(&store, anna.id).await, ["anna@example.com", "anna@example.net", "hello@example.com"]);
        for address in ["ANNA@example.com", "hello@example.com", "anna@EXAMPLE.net"] {
            assert_eq!(owner_of(&store, address).await, Some(anna.id), "{address}");
        }

        assert_eq!(owner_of(&store, "nobody@example.com").await, None);
    }

    async fn an_address_belongs_to_one_mailbox_and_needs_a_domain_of_the_tenant(store) {
        add_domain(&store, "example.com", TENANT_A).await;
        add_domain(&store, "foreign.example", TENANT_B).await;
        let anna = add_mailbox(&store, "anna@example.com", &["hello@example.com"]).await;
        for (address, alias) in [
            ("anna@example.com", "new@example.com"),
            ("hello@example.com", "new@example.com"),
            ("bert@example.com", "hello@example.com"),
            ("bert@foreign.example", "new@example.com"),
            ("bert@example.com", "bert@unknown.example"),
        ] {
            let refused = store.config.add_mailbox(&mailbox(address), &[alias.to_owned()], &[]).await;
            assert!(refused.expect_err("the address is refused").is_conflict(), "{address} {alias}");
            assert_eq!(owner_of(&store, "new@example.com").await, None);
            assert_eq!(owner_of(&store, "bert@example.com").await, None);
        }

        let refused = store.config.add_mailbox_alias(&anna, "anna@foreign.example", START).await;
        assert!(refused.expect_err("the domain is foreign").is_conflict());
    }

    async fn a_domain_names_the_addresses_that_mailboxes_have_in_it(store) {
        let domain = add_domain(&store, "example.com", TENANT_A).await;
        add_domain(&store, "example.net", TENANT_A).await;
        add_mailbox(&store, "bert@example.com", &[]).await;
        add_mailbox(&store, "anna@example.net", &["sales@example.com", "sales@example.net"]).await;
        let deleted = add_mailbox(&store, "carl@example.com", &["carl@example.net"]).await;
        store.config.delete_mailbox(deleted.id, START).await.expect("the mailbox is deleted");
        let addresses = store.config.mailbox_addresses_of_domain(domain.id).await;
        assert_eq!(addresses.expect("readable"), ["bert@example.com", "sales@example.com"]);
        let of_nothing = store.config.mailbox_addresses_of_domain(ids::new_id()).await;
        assert!(of_nothing.expect("readable").is_empty());
    }

    async fn an_alias_can_be_removed_and_the_primary_address_stays(store) {
        add_domain(&store, "example.com", TENANT_A).await;
        let anna = add_mailbox(&store, "anna@example.com", &[]).await;
        store.config.add_mailbox_alias(&anna, "Sales@example.com", START).await.expect("the alias is added");
        assert_eq!(addresses(&store, anna.id).await, ["anna@example.com", "sales@example.com"]);
        for (alias, expected) in
            [("anna@example.com", false), ("SALES@example.com", true), ("sales@example.com", false)]
        {
            let removed = store.config.remove_mailbox_alias(anna.id, alias).await;
            assert_eq!(removed.expect("the change is answered"), expected, "{alias}");
        }
    }

    async fn a_mailbox_change_keeps_its_address(store) {
        add_domain(&store, "example.com", TENANT_A).await;
        let anna = add_mailbox(&store, "anna@example.com", &[]).await;
        let changed = Mailbox {
            display_name: "Anna Example".to_owned(),
            status: MailboxStatus::Suspended,
            quota_bytes: Some(1000),
            daily_send_limit: Some(50),
            external_id: Some("person-7".to_owned()),
            ..anna
        };
        let with_other_address = Mailbox { address: "other@example.com".to_owned(), ..changed.clone() };
        assert!(store.config.update_mailbox(&with_other_address).await.expect("the change is answered"));
        let found = store.config.mailbox_by_external_id(TENANT_A, "person-7").await.expect("readable");
        assert_eq!(found, Some(changed));
        assert_eq!(store.config.mailbox_by_external_id(TENANT_B, "person-7").await.expect("readable"), None);
        assert!(!store.config.update_mailbox(&mailbox("x@example.com")).await.expect("the change is answered"));
    }

    async fn mailboxes_are_paged_by_address_and_filtered(store) {
        add_domain(&store, "example.com", TENANT_A).await;
        let other_domain = add_domain(&store, "example.net", TENANT_A).await;
        let mut ids = Vec::new();
        for address in ["a@example.com", "b@example.com", "c@example.net", "d@example.com"] {
            ids.push(add_mailbox(&store, address, &[]).await.id);
        }

        store.config.delete_mailbox(ids[3], START).await.expect("the mailbox is deleted");
        for (tenant_id, expected) in [(TENANT_A, 3), (TENANT_B, 0)] {
            assert_eq!(store.config.count_mailboxes(tenant_id).await.expect("countable"), expected);
        }

        let list = async |query: MailboxQuery| store.config.mailboxes(&query).await.expect("readable");
        let ids_of = |mailboxes: &[Mailbox]| -> Vec<Uuid> { mailboxes.iter().map(|mailbox| mailbox.id).collect() };
        let first = list(MailboxQuery { limit: 2, ..MailboxQuery::default() }).await;
        assert_eq!(ids_of(&first.items), ids[..2]);
        let rest = list(MailboxQuery { limit: 2, cursor: first.next_cursor, ..MailboxQuery::default() }).await;
        assert_eq!((ids_of(&rest.items).as_slice(), rest.next_cursor), (&ids[2..3], None));
        for (query, expected) in [
            (MailboxQuery { tenant_id: Some(TENANT_B), limit: 9, ..MailboxQuery::default() }, &ids[..0]),
            (MailboxQuery { domain_id: Some(other_domain.id), limit: 9, ..MailboxQuery::default() }, &ids[2..3]),
            (MailboxQuery { status: Some(MailboxStatus::Deleted), limit: 9, ..MailboxQuery::default() }, &ids[3..]),
        ] {
            assert_eq!(ids_of(&list(query).await.items), expected);
        }

        let invalid = MailboxQuery { limit: 9, cursor: Some("nonsense".to_owned()), ..MailboxQuery::default() };
        let error = store.config.mailboxes(&invalid).await.expect_err("the cursor is invalid");
        assert_eq!(error.kind(), StorageErrorKind::InvalidInput);
    }

    async fn a_deleted_mailbox_can_be_restored_until_it_is_purged(store) {
        add_domain(&store, "example.com", TENANT_A).await;
        let config = &store.config;
        let anna = add_mailbox(&store, "anna@example.com", &["hello@example.com"]).await;
        for expected in [true, false] {
            assert_eq!(config.delete_mailbox(anna.id, START).await.expect("the change is answered"), expected);
        }

        assert!(!config.update_mailbox(&anna).await.expect("the change is answered"));
        assert!(!config.restore_mailbox(anna.id, START).await.expect("the change is answered"));
        assert!(config.mailboxes_to_purge(START - MINUTE, 10).await.expect("readable").is_empty());
        assert_eq!(only(config.mailboxes_to_purge(START, 10).await.expect("readable")).id, anna.id);
        assert!(config.restore_mailbox(anna.id, START - MINUTE).await.expect("the change is answered"));
        assert_eq!(config.mailbox(anna.id).await.expect("readable"), Some(anna.clone()));

        config.forget_mailbox(anna.id).await.expect("the mailbox is forgotten");
        assert_eq!(config.mailbox(anna.id).await.expect("readable"), None);
        assert_eq!(owner_of(&store, "hello@example.com").await, None);
        add_mailbox(&store, "hello@example.com", &["anna@example.com"]).await;
    }

    async fn a_domain_with_mailboxes_is_deleted_only_when_asked(store) {
        let domain = add_domain(&store, "example.com", TENANT_A).await;
        let anna = add_mailbox(&store, "anna@example.com", &[]).await;
        let refused = store.config.delete_domain(domain.id, false).await.expect("the removal is answered");
        assert_eq!(refused, DomainRemoval::HasMailboxes);
        assert!(store.config.domain(domain.id).await.expect("readable").is_some());
        let removed = store.config.delete_domain(domain.id, true).await.expect("the removal is answered");
        assert_eq!(removed, DomainRemoval::Removed);
        assert_eq!(store.config.count_mailboxes(TENANT_A).await.expect("countable"), 0);
        let left = store.config.mailbox(anna.id).await.expect("readable").expect("the mail is purged later");
        assert_eq!(left.status, MailboxStatus::Deleted);
        assert_eq!(owner_of(&store, "anna@example.com").await, None);
    }

    async fn a_mailbox_has_one_signature_that_goes_with_it(store) {
        add_domain(&store, "example.com", TENANT_A).await;
        let config = &store.config;
        let anna = add_mailbox(&store, "anna@example.com", &[]).await;
        let read = async |id| config.mailbox_signature(id).await.expect("readable");
        assert_eq!(read(anna.id).await, None);
        let first = signature(anna.id);
        let second = MailboxSignature { on_replies: true, changed_at: START + MINUTE, ..first.clone() };
        for expected in [first, second] {
            config.set_mailbox_signature(&expected).await.expect("the signature is saved");
            assert_eq!(read(anna.id).await, Some(expected));
        }

        assert_eq!(read(ids::new_id()).await, None);
        config.delete_mailbox(anna.id, START).await.expect("the mailbox is deleted");
        config.forget_mailbox(anna.id).await.expect("the mailbox is forgotten");
        assert_eq!(read(anna.id).await, None);
    }

    async fn members_see_their_mailboxes_with_their_permission(store) {
        add_domain(&store, "example.com", TENANT_A).await;
        let config = &store.config;
        let user = add_user(&store, "anna", DashboardRole::Member).await.id;
        let support = add_mailbox(&store, "support@example.com", &[]).await;
        let anna = add_mailbox(&store, "anna@example.com", &[]).await;
        for (mailbox_id, permission) in [
            (support.id, MailboxPermission::Read),
            (anna.id, MailboxPermission::Manage),
            (support.id, MailboxPermission::Send),
        ] {
            let member = MailboxMember { mailbox_id, user_id: user, permission, created_at: START };
            config.set_mailbox_member(&member).await.expect("the member is saved");
        }

        let memberships = config.mailboxes_of_user(user).await.expect("readable");
        let memberships: Vec<_> =
            memberships.iter().map(|membership| (membership.mailbox.id, membership.permission)).collect();
        assert_eq!(memberships, [(anna.id, MailboxPermission::Manage), (support.id, MailboxPermission::Send)]);
        assert_eq!(only(config.mailbox_members(support.id).await.expect("readable")).user_id, user);
        let permission = async |user_id| config.mailbox_permission(support.id, user_id).await.expect("readable");
        assert_eq!(permission(user).await, Some(MailboxPermission::Send));
        assert_eq!(permission(ids::new_id()).await, None);
        config.delete_mailbox(anna.id, START).await.expect("the mailbox is deleted");
        assert_eq!(config.mailboxes_of_user(user).await.expect("readable").len(), 1);
        for expected in [true, false] {
            let removed = config.remove_mailbox_member(support.id, user).await;
            assert_eq!(removed.expect("the change is answered"), expected);
        }
    }

    async fn admin_keys_are_found_by_hash_and_revoked_once(store) {
        let config = &store.config;
        let key = admin_api_key();
        config.add_admin_api_key(&key).await.expect("the key is saved");
        config.touch_admin_api_key(key.id, START + MINUTE).await.expect("the key is touched");
        for expected in [true, false] {
            let revoked = config.revoke_admin_api_key(key.id, START + HOUR).await;
            assert_eq!(revoked.expect("the change is answered"), expected);
        }

        let expected =
            AdminApiKey { last_used_at: Some(START + MINUTE), revoked_at: Some(START + HOUR), ..key.clone() };
        assert_eq!(config.find_admin_api_key(&key.key_hash).await.expect("readable"), Some(expected.clone()));
        assert_eq!(config.admin_api_keys().await.expect("readable"), [expected]);
        assert_eq!(config.find_admin_api_key(&[4; 32]).await.expect("readable"), None);
    }

    async fn an_agent_connection_is_found_by_its_key_until_it_is_revoked(store) {
        let config = &store.config;
        let user = add_user(&store, "anna", DashboardRole::Member).await.id;
        let agent = connection(user, "Assistant");
        config.upsert_agent_connection(&agent).await.expect("the connection is saved");
        assert_eq!(config.find_agent_connection_by_key(&[1; 32]).await.expect("readable"), Some(agent.clone()));
        assert_eq!(config.agent_connections(user).await.expect("readable"), slice::from_ref(&agent));
        let token = UserAccessToken {
            token_hash: vec![5; 32],
            user_id: user,
            agent_connection_id: Some(agent.id),
            audience: Some("https://mail.example.com/mcp".to_owned()),
            created_at: START,
            expires_at: START + HOUR,
        };
        config.add_access_token(&token).await.expect("the token is saved");
        for (user_id, expected) in [(ids::new_id(), false), (user, true), (user, false)] {
            let revoked = config.revoke_agent_connection(user_id, agent.id, START + HOUR).await;
            assert_eq!(revoked.expect("the change is answered"), expected);
        }

        assert_eq!(config.find_agent_connection_by_key(&[1; 32]).await.expect("readable"), None);
        assert_eq!(config.find_access_token(&token.token_hash).await.expect("readable"), None);
        assert!(config.agent_connections(user).await.expect("readable").is_empty());
        let kept = config.agent_connection(agent.id).await.expect("readable").expect("the record stays");
        assert_eq!(kept.revoked_at, Some(START + HOUR));
        assert_eq!((kept.key_hash, kept.refresh_token_hash, kept.refresh_secret), (None, None, None));
    }

    async fn an_agent_sends_up_to_its_daily_limit(store) {
        let config = &store.config;
        let user = add_user(&store, "anna", DashboardRole::Member).await.id;
        let agent = AgentConnection { daily_send_limit: 5, ..connection(user, "Assistant") };
        config.upsert_agent_connection(&agent).await.expect("the connection is saved");
        let send = async |at| config.try_count_agent_send(agent.id, at).await.expect("answered");
        let sent = together((0..8).map(|_| send(START))).await;
        assert_eq!(sent.into_iter().filter(|counted| *counted).count(), 5);
        config.take_back_agent_send(agent.id, START).await.expect("the send is taken back");
        assert_eq!((send(START).await, send(START).await), (true, false));

        assert!(send(START + DAY).await);
        config.take_back_agent_send(agent.id, START).await.expect("the send of another day is ignored");
        let kept = config.agent_connection(agent.id).await.expect("readable").expect("the connection");
        assert_eq!((kept.sent_on(START), kept.sent_on(START + DAY)), (0, 1));
        assert!(config.revoke_agent_connection(user, agent.id, START + DAY).await.expect("answered"));
        assert!(!send(START + DAY).await);
    }

    async fn new_permissions_leave_the_count_and_the_keys_of_an_agent(store) {
        let config = &store.config;
        let user = add_user(&store, "anna", DashboardRole::Member).await.id;
        let agent = connection(user, "Assistant");
        config.upsert_agent_connection(&agent).await.expect("the connection is saved");
        assert!(config.try_count_agent_send(agent.id, START).await.expect("answered"));
        let changed = AgentConnection {
            name: "Trợ lý".to_owned(),
            mailbox_ids: vec![ids::new_id()],
            can_draft: false,
            can_organize: true,
            send_mode: AgentSendMode::Direct,
            recipient_rule: AgentRecipientRule::KnownContacts,
            recipients: Vec::new(),
            daily_send_limit: 3,
            key_hash: None,
            refresh_token_hash: None,
            ..agent.clone()
        };
        assert!(config.update_agent_permissions(&changed).await.expect("answered"));
        let expected = AgentConnection {
            key_hash: agent.key_hash.clone(),
            refresh_token_hash: agent.refresh_token_hash.clone(),
            send_count: 1,
            ..changed.clone()
        };
        let stored = config.agent_connection(agent.id).await.expect("readable").expect("the connection");
        assert_eq!(stored.sent_on(START), 1);
        assert_eq!(AgentConnection { send_day: 0, ..stored }, expected);
        let foreign = AgentConnection { user_id: ids::new_id(), ..changed };
        assert!(!config.update_agent_permissions(&foreign).await.expect("answered"));
    }

    async fn a_refresh_token_works_once(store) {
        let user = add_user(&store, "anna", DashboardRole::Member).await.id;
        let agent = connection(user, "Assistant");
        store.config.upsert_agent_connection(&agent).await.expect("the connection is saved");
        let rotations = together((10..14_u8).map(|next| {
            let store = &store;
            async move { store.config.rotate_refresh_token(&[2; 32], &[next; 32], START + HOUR).await }
        }))
        .await;
        let rotated: Vec<AgentConnection> =
            rotations.into_iter().filter_map(|rotation| rotation.expect("the rotation is answered")).collect();
        let rotated = only(rotated);
        assert_eq!((rotated.id, rotated.last_used_at), (agent.id, Some(START + HOUR)));
        let stored = store.config.agent_connection(agent.id).await.expect("readable").expect("the connection");
        assert_eq!(stored.refresh_token_hash, rotated.refresh_token_hash);
        assert_eq!(stored.previous_refresh_token_hash, Some(vec![2; 32]));
        assert_eq!(stored.refresh_token_rotated_at, Some(START + HOUR));
        let current = stored.refresh_token_hash.clone().expect("a current token");
        let find = async |hash: &[u8]| {
            store.config.find_agent_connection_by_refresh_token(hash).await.expect("readable")
        };
        assert_eq!(find(&current).await, Some(stored.clone()));
        assert_eq!(find(&[2; 32]).await, Some(stored));
        assert_eq!(find(&[99; 32]).await, None);
    }

    async fn refresh_tokens_start_once_and_never_for_a_revoked_agent(store) {
        let config = &store.config;
        let user = add_user(&store, "anna", DashboardRole::Member).await.id;
        let fresh = AgentConnection {
            refresh_token_hash: None,
            refresh_token_rotated_at: None,
            refresh_secret: None,
            ..connection(user, "Assistant")
        };
        let revoked = AgentConnection {
            id: ids::new_id(),
            key_hash: None,
            revoked_at: Some(START),
            ..fresh.clone()
        };
        for agent in [&fresh, &revoked] {
            config.upsert_agent_connection(agent).await.expect("the connection is saved");
        }

        let start = async |id, hash: u8| {
            config.start_refresh_tokens(id, &[hash; 32], &[8; 32], START + MINUTE).await.expect("answered")
        };
        assert!(!start(revoked.id, 20).await);
        assert_eq!((start(fresh.id, 21).await, start(fresh.id, 22).await), (true, false));
        let stored = config.agent_connection(fresh.id).await.expect("readable").expect("the connection");
        assert_eq!(stored.refresh_token_hash, Some(vec![21; 32]));
        assert_eq!(stored.refresh_secret, Some(vec![8; 32]));
        assert_eq!(stored.refresh_token_rotated_at, Some(START + MINUTE));
    }

    async fn ended_agent_connections_are_deleted_and_working_ones_stay(store) {
        let config = &store.config;
        let user = add_user(&store, "anna", DashboardRole::Member).await.id;
        let bare = AgentConnection {
            key_hash: None,
            refresh_token_hash: None,
            refresh_token_rotated_at: None,
            ..connection(user, "Assistant")
        };
        let agents = [
            ("revoked long ago", AgentConnection { revoked_at: Some(START), ..bare.clone() }, false),
            ("just revoked", AgentConnection { revoked_at: Some(START + 5 * DAY), ..bare.clone() }, true),
            ("never finished", bare.clone(), false),
            ("being connected", AgentConnection { created_at: START + 5 * DAY, ..bare.clone() }, true),
            ("with an old key", AgentConnection { key_hash: Some(vec![1; 32]), ..bare.clone() }, true),
            (
                "not refreshed",
                AgentConnection {
                    refresh_token_hash: Some(vec![2; 32]),
                    refresh_token_rotated_at: Some(START),
                    ..bare.clone()
                },
                false,
            ),
            (
                "refreshed",
                AgentConnection {
                    refresh_token_hash: Some(vec![3; 32]),
                    refresh_token_rotated_at: Some(START + 5 * DAY),
                    ..bare
                },
                true,
            ),
        ];
        let agents = agents.map(|(name, agent, stays)| (name, AgentConnection { id: ids::new_id(), ..agent }, stays));
        for (_, agent, _) in &agents {
            config.upsert_agent_connection(agent).await.expect("the connection is saved");
        }

        let cutoff = START + DAY;
        let ended =
            EndedAgentConnections { revoked_before: cutoff, unfinished_before: cutoff, unused_before: cutoff };
        assert_eq!(config.delete_ended_agent_connections(ended).await.expect("connections are purged"), 3);
        for (name, agent, stays) in agents {
            let found = config.agent_connection(agent.id).await.expect("readable");
            assert_eq!(found.is_some(), stays, "{name}");
        }
    }

    async fn an_authorization_code_is_taken_once_and_in_time(store) {
        let config = &store.config;
        let user = add_user(&store, "anna", DashboardRole::Member).await.id;
        let agent = connection(user, "Assistant");
        for number in [1, 2, 3] {
            config.add_oauth_code(&agent, &code(agent.id, number)).await.expect("the code is saved");
        }

        let take = async |number, now| config.take_oauth_code(&[number; 32], now).await.expect("answered");
        assert_eq!(take(1, START).await, Some(code(agent.id, 1)));
        assert_eq!(take(1, START).await, None);
        assert_eq!(take(2, START + MINUTE).await, None);
        assert_eq!(config.delete_expired_oauth_codes(START + MINUTE).await.expect("codes are purged"), 1);
        assert_eq!(take(3, START).await, None);
        assert_eq!(config.agent_connection(agent.id).await.expect("readable"), Some(agent));
    }

    async fn an_unused_oauth_client_is_removed(store) {
        let config = &store.config;
        let user = add_user(&store, "anna", DashboardRole::Member).await.id;
        config.upsert_agent_connection(&connection(user, "Assistant")).await.expect("the connection is saved");
        for client_id in ["client-1", "client-2"] {
            config.upsert_oauth_client(&oauth_client(client_id)).await.expect("the client is saved");
        }

        assert_eq!(config.delete_unused_oauth_clients(START).await.expect("clients are purged"), 0);
        assert_eq!(config.delete_unused_oauth_clients(START + DAY).await.expect("clients are purged"), 1);
        assert_eq!(config.oauth_client("client-1").await.expect("readable"), Some(oauth_client("client-1")));
        assert_eq!(config.oauth_client("client-2").await.expect("readable"), None);
    }

    async fn an_import_has_one_worker_and_forgets_its_password_when_it_ends(store) {
        add_domain(&store, "example.com", TENANT_A).await;
        let config = &store.config;
        let mailbox_id = add_mailbox(&store, "anna@example.com", &[]).await.id;
        let added = import(mailbox_id);
        config.add_mail_import(&added, None).await.expect("the import is saved");
        let claim = async |owner: &str, now| config.claim_mail_import(owner, MINUTE, now).await.expect("answered");
        let running = MailImport { state: MailImportState::Running, ..added.clone() };
        assert_eq!(claim("w1", START).await, Some(running.clone()));
        assert_eq!(claim("w2", START).await, None);
        assert_eq!(claim("w2", START + MINUTE).await, Some(running.clone()));

        let progress = progress(r#"{"INBOX":7}"#, 6);
        for (owner, expected) in [("w1", false), ("w2", true)] {
            let saved = config.save_mail_import_progress(added.id, owner, &progress, START + HOUR).await;
            assert_eq!(saved.expect("the progress is answered"), expected);
        }

        for (owner, try_again_at, from, expected) in [
            ("w1", None, START, false),
            ("w2", Some(START + 5 * MINUTE), START + 4 * MINUTE, false),
            ("w2", Some(START + 5 * MINUTE), START + 5 * MINUTE, true),
        ] {
            config.release_mail_import(owner, try_again_at).await.expect("the import is released");
            assert_eq!(claim("w2", from).await.is_some(), expected, "{owner} {try_again_at:?} {from}");
        }

        config.release_mail_import("w2", None).await.expect("the import is released");
        let resumed = claim("w3", START).await.expect("a released import is free");
        assert_eq!((resumed.progress_json.as_str(), resumed.copied_messages), (r#"{"INBOX":7}"#, 6));
        for expected in [true, false] {
            let error = Some("The password was refused.");
            let finished = config.finish_mail_import(added.id, MailImportState::Failed, error, START + HOUR).await;
            assert_eq!(finished.expect("the change is answered"), expected);
        }

        let failed = config.mail_import(mailbox_id, added.id).await.expect("readable").expect("the import");
        assert_eq!((failed.connection_protected, failed.finished_at), (None, Some(START + HOUR)));
        assert_eq!(claim("w4", START + DAY).await, None);
        let restarted = config.restart_mail_import(added.id, Some(&[8, 8]), r#"{"INBOX":8}"#).await;
        assert!(restarted.expect("the change is answered"));
        let restarted = claim("w4", START + DAY).await.expect("a restarted import is free");
        assert_eq!((restarted.connection_protected, restarted.last_error), (Some(vec![8, 8]), None));
        assert_eq!(restarted.progress_json, r#"{"INBOX":8}"#);
        assert_eq!(config.mail_imports(mailbox_id).await.expect("readable").len(), 1);
        assert_eq!(config.mail_import(ids::new_id(), added.id).await.expect("readable"), None);
    }

    async fn a_paused_import_waits_until_it_is_resumed_or_closed(store) {
        add_domain(&store, "example.com", TENANT_A).await;
        let config = &store.config;
        let mailbox_id = add_mailbox(&store, "anna@example.com", &[]).await.id;
        let added = import(mailbox_id);
        config.add_mail_import(&added, None).await.expect("the import is saved");
        let claim = async |owner: &str, now| config.claim_mail_import(owner, MINUTE, now).await.expect("answered");
        let pause = async || config.pause_mail_import(added.id, START + DAY).await.expect("answered");
        let resume = async || config.resume_mail_import(added.id).await.expect("answered");
        let close = async |now| config.close_abandoned_mail_imports("gave_up", now).await.expect("answered");
        assert!(claim("w1", START).await.is_some());
        assert_eq!((resume().await, pause().await, pause().await), (false, true, false));
        let saved = config.save_mail_import_progress(added.id, "w1", &progress("{}", 1), START + HOUR).await;
        assert!(!saved.expect("the progress is answered"), "a paused import has no worker");
        config.release_mail_import("w1", None).await.expect("answered");
        assert_eq!(claim("w2", START + 2 * DAY).await, None);

        assert_eq!((close(START + HOUR).await, resume().await), (0, true));
        assert!(claim("w2", START).await.is_some());
        assert_eq!(close(START + 2 * DAY).await, 0, "a worker's import is taken over instead");

        assert!(pause().await);
        assert_eq!((close(START + DAY).await, close(START + DAY).await), (1, 0));
        let closed = config.mail_import(mailbox_id, added.id).await.expect("readable").expect("the import");
        assert_eq!((closed.state, closed.last_error.as_deref()), (MailImportState::Failed, Some("gave_up")));
        assert_eq!((closed.finished_at, closed.connection_protected), (Some(START + DAY), None));
        assert_eq!((pause().await, resume().await), (false, false));
    }

    async fn an_import_of_files_is_moved_on_by_its_parts_only(store) {
        add_domain(&store, "example.com", TENANT_A).await;
        let config = &store.config;
        let mailbox_id = add_mailbox(&store, "anna@example.com", &[]).await.id;
        let added = MailImport {
            source: MailImportSource::File,
            state: MailImportState::Running,
            connection_protected: None,
            ..import(mailbox_id)
        };
        config.add_mail_import(&added, Some(START + HOUR)).await.expect("the import is saved");
        let claimed = config.claim_mail_import("w1", MINUTE, START + 2 * HOUR).await.expect("answered");
        assert_eq!(claimed, None);
        assert!(!config.pause_mail_import(added.id, START + DAY).await.expect("answered"));

        let save = async |previous: &str, next: &str, copied| {
            let next = progress(next, copied);
            config.save_mail_import_upload(added.id, previous, &next, START + 2 * HOUR).await.expect("answered")
        };
        for (previous, next, copied, is_saved) in [
            ("{}", r#"{"next":100}"#, 3, true),
            ("{}", r#"{"next":100}"#, 3, false),
            (r#"{"next":100}"#, r#"{"next":200}"#, 5, true),
        ] {
            assert_eq!(save(previous, next, copied).await, is_saved, "{previous} {next}");
        }

        let running = config.mail_import(mailbox_id, added.id).await.expect("readable").expect("the import");
        assert_eq!((running.progress_json.as_str(), running.copied_messages), (r#"{"next":200}"#, 5));
        let close = async |now| config.close_abandoned_mail_imports("upload_stopped", now).await.expect("answered");
        assert_eq!((close(START + HOUR).await, close(START + 2 * HOUR).await), (0, 1));
        assert!(!save(r#"{"next":200}"#, "{}", 6).await);
    }

    async fn only_the_latest_finished_imports_are_kept(store) {
        add_domain(&store, "example.com", TENANT_A).await;
        let config = &store.config;
        let mailbox_id = add_mailbox(&store, "anna@example.com", &[]).await.id;
        let other_mailbox_id = add_mailbox(&store, "bob@example.com", &[]).await.id;
        let mut added = Vec::new();
        for (minutes, mailbox_id, is_finished) in [
            (0, mailbox_id, false),
            (1, mailbox_id, true),
            (2, mailbox_id, true),
            (3, mailbox_id, true),
            (0, other_mailbox_id, true),
        ] {
            let import = MailImport { created_at: START + minutes * MINUTE, ..import(mailbox_id) };
            config.add_mail_import(&import, None).await.expect("the import is saved");
            if is_finished {
                let finished = config.finish_mail_import(import.id, MailImportState::Completed, None, START + HOUR);
                assert!(finished.await.expect("the import is finished"));
            }

            added.push(import.id);
        }

        assert_eq!(config.forget_finished_mail_imports(mailbox_id, 2).await.expect("answered"), 1);
        let kept = async |mailbox_id| -> Vec<Uuid> {
            let imports = config.mail_imports(mailbox_id).await.expect("readable");
            imports.into_iter().map(|import| import.id).collect()
        };
        assert_eq!(kept(mailbox_id).await, [added[3], added[2], added[0]]);
        assert_eq!(kept(other_mailbox_id).await, [added[4]]);
    }

    async fn a_linked_server_needs_an_open_request_and_a_free_address(store) {
        let config = &store.config;
        add_domain(&store, "example.com", TENANT_A).await;
        add_mailbox(&store, "anna@example.com", &[]).await;
        let user_id = ids::new_id();
        let link = |digit: u8| GatewayLink { secret_hash: vec![digit; 32], ..gateway_link(user_id) };
        let first = link(1);
        let approve = async |link: &GatewayLink, address: &str, max| {
            config.approve_gateway_link(link, address, max).await.expect("the approval is answered")
        };
        assert_eq!(approve(&first, "laptop@example.com", 5).await, GatewayLinkApproval::RequestGone);
        assert_eq!(store.link_server(&first, "Laptop@Example.com").await, GatewayLinkApproval::Linked);
        assert_eq!(config.gateway_links().await.expect("readable"), slice::from_ref(&first));
        assert_eq!(config.gateway_links_of_user(user_id).await.expect("readable"), slice::from_ref(&first));
        assert_eq!(config.gateway_link(first.id).await.expect("readable").as_ref(), Some(&first));
        assert_eq!(config.find_gateway_link(&[1; 32]).await.expect("readable").as_ref(), Some(&first));
        assert_eq!(config.gateway_link_by_address("LAPTOP@example.com").await.expect("readable"), Some(first));
        for address in ["laptop@example.com", "anna@example.com"] {
            let taken = config.approve_gateway_link(&link(2), address, 5).await.expect("answered");
            assert_eq!(taken, GatewayLinkApproval::AddressTaken, "{address}");
        }

        assert_eq!(approve(&link(2), "other@example.com", 1).await, GatewayLinkApproval::TooManyLinks);
        let late = GatewayLink { created_at: START + HOUR, ..link(3) };
        assert_eq!(store.link_server(&late, "late@example.com").await, GatewayLinkApproval::RequestGone);
        assert_eq!(config.gateway_link_by_address("late@example.com").await.expect("readable"), None);
    }

    async fn a_link_request_is_found_until_it_expires(store) {
        let config = &store.config;
        let (first, second) = (link_request(&[1; 32], "BCDF-GHJK"), link_request(&[2; 32], "LMNP-QRST"));
        for request in [&first, &second] {
            config.add_gateway_link_request(request).await.expect("the request is saved");
        }

        let same_code = config.add_gateway_link_request(&link_request(&[3; 32], "BCDF-GHJK")).await;
        assert!(same_code.is_err_and(|error| error.is_conflict()));
        for (at, expected) in [(START, Some(&first)), (START + 10 * MINUTE, None)] {
            assert_eq!(config.gateway_link_request("BCDF-GHJK", at).await.expect("readable").as_ref(), expected);
            assert_eq!(config.find_gateway_link_request(&[1; 32], at).await.expect("readable").as_ref(), expected);
        }

        for expected in [true, false] {
            assert_eq!(config.delete_gateway_link_request("BCDF-GHJK").await.expect("answered"), expected);
        }

        for (at, expected) in [(START + MINUTE, 0), (START + 10 * MINUTE, 1)] {
            assert_eq!(config.delete_expired_gateway_link_requests(at).await.expect("answered"), expected);
        }
    }

    async fn a_linked_server_replaces_its_addresses_and_learns_which_are_taken(store) {
        let config = &store.config;
        add_domain(&store, "example.com", TENANT_A).await;
        add_mailbox(&store, "anna@example.com", &["hello@example.com"]).await;
        let first = GatewayLink { secret_hash: vec![1; 32], ..gateway_link(ids::new_id()) };
        let second = GatewayLink { secret_hash: vec![2; 32], ..gateway_link(ids::new_id()) };
        store.link_server(&first, "one@example.com").await;
        store.link_server(&second, "two@example.com").await;
        for (wanted, taken, held) in [
            (vec!["one@example.com", "Bot@example.com"], vec![], vec!["one@example.com", "bot@example.com"]),
            (
                vec!["bot@example.com", "hello@example.com", "two@example.com"],
                vec!["hello@example.com", "two@example.com"],
                vec!["bot@example.com"],
            ),
            (vec![], vec![], vec![]),
        ] {
            let wanted: Vec<String> = wanted.into_iter().map(str::to_owned).collect();
            let answer = config.replace_gateway_addresses(&first, &wanted, START + MINUTE).await;
            assert_eq!(answer.expect("the addresses are saved"), taken);
            assert_eq!(store.linked_addresses(&first).await, held);
        }

        assert_eq!(store.linked_addresses(&second).await, ["two@example.com"]);
        let of_everyone = config.gateway_addresses(None).await.expect("readable");
        assert_eq!(only(of_everyone).link_id, second.id);
    }

    async fn a_mailbox_cannot_take_the_address_of_a_linked_server(store) {
        add_domain(&store, "example.com", TENANT_A).await;
        let anna = add_mailbox(&store, "anna@example.com", &[]).await;
        store.link_server(&gateway_link(ids::new_id()), "laptop@example.com").await;
        let alias = store.config.add_mailbox_alias(&anna, "Laptop@example.com", START).await;
        assert!(alias.is_err_and(|error| error.is_conflict()));
        let taken = Mailbox { domain_id: anna.domain_id, ..mailbox("laptop@example.com") };
        let added = store.config.add_mailbox(&taken, &[], &[]).await;
        assert!(added.is_err_and(|error| error.is_conflict()));
    }

    async fn a_linked_server_writes_to_a_limited_number_of_recipients_a_day(store) {
        let config = &store.config;
        let link = gateway_link(ids::new_id());
        store.link_server(&link, "laptop@example.com").await;
        for (recipients, at, expected) in [
            (4, START, false),
            (2, START, true),
            (2, START, false),
            (1, START, true),
            (1, START, false),
            (3, START + DAY, true),
        ] {
            let counted = config.try_count_gateway_send(link.id, recipients, 3, at).await.expect("answered");
            assert_eq!(counted, expected, "{recipients} at {at}");
        }

        config.take_back_gateway_send(link.id, 1, START).await.expect("saved");
        config.take_back_gateway_send(link.id, 3, START + DAY).await.expect("saved");
        config.touch_gateway_link(link.id, START + HOUR).await.expect("saved");
        let changed = config.gateway_link(link.id).await.expect("readable").expect("the link exists");
        assert_eq!((changed.sent_on(START + DAY), changed.last_connected_at), (0, START + HOUR));
        assert!(!config.try_count_gateway_send(ids::new_id(), 1, 2, START).await.expect("answered"));
    }

    async fn a_linked_server_remembers_who_wrote_to_it(store) {
        let config = &store.config;
        let link = gateway_link(ids::new_id());
        store.link_server(&link, "laptop@example.com").await;
        let writers = ["Bob@example.net".to_owned(), "eve@example.net".to_owned()];
        for addresses in [&writers[..1], &writers[..], &[]] {
            config.add_gateway_correspondents(link.id, addresses, START).await.expect("saved");
        }

        for (link_id, address, expected) in [
            (link.id, "bob@Example.net", true),
            (link.id, "eve@example.net", true),
            (link.id, "carol@example.net", false),
            (ids::new_id(), "bob@example.net", false),
        ] {
            let known = config.is_gateway_correspondent(link_id, address).await.expect("readable");
            assert_eq!(known, expected, "{address}");
        }
    }

    async fn an_ended_link_leaves_nothing_behind(store) {
        let config = &store.config;
        let domain = add_domain(&store, "example.net", TENANT_A).await;
        let person = add_user(&store, "anna", DashboardRole::Member).await;
        let writer = ["bob@example.org".to_owned()];
        for (way, digit) in [("link", 1), ("user", 2), ("domain", 3)] {
            let link = GatewayLink {
                domain_id: domain.id,
                is_shared: false,
                secret_hash: vec![digit; 32],
                ..gateway_link(if way == "user" { person.id } else { ids::new_id() })
            };
            assert_eq!(store.link_server(&link, "laptop@example.net").await, GatewayLinkApproval::Linked, "{way}");
            config.add_gateway_correspondents(link.id, &writer, START).await.expect("saved");
            assert!(config.has_linked_servers(domain.id).await.expect("readable"), "{way}");
            match way {
                "link" => {
                    assert!(config.delete_gateway_link(link.id).await.expect("answered"));
                    assert!(!config.delete_gateway_link(link.id).await.expect("answered"));
                }
                "user" => {
                    let removed = config.delete_dashboard_user(person.id).await.expect("answered");
                    assert_eq!(removed, DashboardUserRemoval::Removed);
                }
                _ => {
                    let removed = config.delete_domain(domain.id, false).await.expect("answered");
                    assert_eq!(removed, DomainRemoval::Removed);
                }
            }

            assert_eq!(config.gateway_link(link.id).await.expect("readable"), None, "{way}");
            assert!(store.linked_addresses(&link).await.is_empty(), "{way}");
            let known = config.is_gateway_correspondent(link.id, "bob@example.org").await;
            assert!(!known.expect("readable") && !config.has_linked_servers(domain.id).await.expect("readable"));
        }
    }

    async fn a_shared_address_never_goes_to_someone_else(store) {
        let config = &store.config;
        let domain = add_domain(&store, "example.net", TENANT_A).await;
        let anna = add_user(&store, "anna", DashboardRole::Member).await.id;
        let bob = ids::new_id();
        let mut digit = 0;
        let mut link_of = |user_id| {
            digit += 1;
            GatewayLink { domain_id: domain.id, secret_hash: vec![digit; 32], ..gateway_link(user_id) }
        };
        let (first, of_bob, second) = (link_of(anna), link_of(bob), link_of(anna));
        assert_eq!(store.link_server(&first, "laptop@example.net").await, GatewayLinkApproval::Linked);
        assert!(config.delete_gateway_link(first.id).await.expect("answered"));
        assert_eq!(store.link_server(&of_bob, "laptop@example.net").await, GatewayLinkApproval::AddressTaken);
        assert_eq!(store.link_server(&second, "laptop@example.net").await, GatewayLinkApproval::Linked);
        config.delete_dashboard_user(anna).await.expect("answered");
        assert!(store.linked_addresses(&second).await.is_empty());
        let again = config.approve_gateway_link(&of_bob, "laptop@example.net", 5).await;
        assert_eq!(again.expect("answered"), GatewayLinkApproval::AddressTaken);
        config.delete_domain(domain.id, false).await.expect("answered");
        let again = config.approve_gateway_link(&of_bob, "laptop@example.net", 5).await;
        assert_eq!(again.expect("answered"), GatewayLinkApproval::Linked);
    }

    async fn nobody_uses_up_the_addresses_of_the_shared_domain(store) {
        let config = &store.config;
        let user_id = ids::new_id();
        let link_of = |digit: u8| GatewayLink { secret_hash: vec![digit; 32], ..gateway_link(user_id) };
        for digit in 1..=20 {
            let link = link_of(digit);
            let address = format!("name-{digit}@example.net");
            assert_eq!(store.link_server(&link, &address).await, GatewayLinkApproval::Linked);
            assert!(config.delete_gateway_link(link.id).await.expect("answered"));
        }

        let another = store.link_server(&link_of(21), "another@example.net").await;
        assert_eq!(another, GatewayLinkApproval::TooManyFormerAddresses);
        let own = config.approve_gateway_link(&link_of(21), "name-7@example.net", 5).await;
        assert_eq!(own.expect("answered"), GatewayLinkApproval::Linked);
    }

    async fn a_connection_to_a_gateway_comes_and_goes_with_its_domain_and_relay(store) {
        let config = &store.config;
        for removes_domain in [false, true] {
            let domain = domain(&format!("{removes_domain}.example"), TENANT_A);
            let connection = gateway_connection(domain.id);
            let relay_route = RelayRoute { id: connection.id, ..route("gateway", 1) };
            config.add_gateway_connection(&connection, &domain, &relay_route).await.expect("the connection is saved");
            assert_eq!(config.gateway_connections().await.expect("readable"), slice::from_ref(&connection));
            let found = config.gateway_connection_of_domain(domain.id).await.expect("readable");
            assert_eq!(found, Some(connection.clone()));
            assert_eq!(config.relay_routes().await.expect("readable"), [relay_route]);
            assert!(config.domain(domain.id).await.expect("readable").is_some());
            if removes_domain {
                config.delete_domain(domain.id, true).await.expect("the domain is removed");
            } else {
                assert!(config.delete_gateway_connection(connection.id).await.expect("answered"));
                assert!(!config.delete_gateway_connection(connection.id).await.expect("answered"));
            }

            assert!(config.gateway_connections().await.expect("readable").is_empty());
            assert!(config.relay_routes().await.expect("readable").is_empty());
            assert_eq!(config.domain(domain.id).await.expect("readable").is_none(), removes_domain);
        }
    }

    async fn usage_of_days_is_added_up_by_tenant_domain_and_mailbox(store) {
        let config = &store.config;
        assert_eq!(config.last_usage_day().await.expect("readable"), None);
        config.save_usage_snapshots(&a_day_of_usage(10)).await.expect("the usage is saved");
        assert_eq!(config.last_usage_day().await.expect("readable"), Some(10));
        let mut corrected = a_day_of_usage(10);
        corrected.iter_mut().for_each(|one| one.message_count = 2);
        config.save_usage_snapshots(&corrected).await.expect("the usage is replaced");
        config.save_usage_snapshots(&a_day_of_usage(11)).await.expect("the usage is saved");

        let rows = |usage: &DailyUsage| {
            let bytes = (usage.mailbox_bytes, usage.inbound_bytes, usage.history_bytes);
            let owner = (usage.tenant_id, usage.domain_id, usage.mailbox_id);
            (usage.day, owner, bytes, usage.message_count, usage.mailbox_count)
        };
        let (shop, blog) = (Some(SHOP), Some(BLOG));
        for (level, tenant_id, first_day, expected) in [
            (UsageLevel::Tenant, None, 10, vec![
                (10, (TENANT_A, None, None), (111, 5, 7), 8, 3),
                (10, (TENANT_B, None, None), (0, 0, 9), 2, 0),
                (11, (TENANT_A, None, None), (111, 5, 7), 4, 3),
                (11, (TENANT_B, None, None), (0, 0, 9), 1, 0),
            ]),
            (UsageLevel::Domain, Some(TENANT_A), 11, vec![
                (11, (TENANT_A, shop, None), (11, 5, 7), 3, 2),
                (11, (TENANT_A, blog, None), (100, 0, 0), 1, 1),
            ]),
            (UsageLevel::Domain, Some(TENANT_B), 11, vec![(11, (TENANT_B, None, None), (0, 0, 9), 1, 0)]),
            (UsageLevel::Mailbox, None, 11, vec![
                (11, (TENANT_A, shop, Some(FIRST)), (1, 0, 0), 1, 1),
                (11, (TENANT_A, shop, Some(SECOND)), (10, 0, 0), 1, 1),
                (11, (TENANT_A, blog, Some(FIRST)), (100, 0, 0), 1, 1),
            ]),
        ] {
            let query = UsageQuery { level, tenant_id, first_day, last_day: 11, limit: 100, cursor: None };
            let whole = config.daily_usage(&query).await.expect("the usage is readable");
            assert_eq!(whole.items.iter().map(rows).collect::<Vec<_>>(), expected, "{level:?}");
            assert_eq!(whole.next_cursor, None);

            let (mut one_by_one, mut query) = (Vec::new(), UsageQuery { limit: 1, ..query });
            loop {
                let page = config.daily_usage(&query).await.expect("the usage is readable");
                one_by_one.extend(page.items);
                query.cursor = page.next_cursor;
                if query.cursor.is_none() {
                    break;
                }
            }

            assert_eq!(one_by_one, whole.items, "{level:?}");
        }

        for broken in ["!", "MTA6bm9ib2R5"] {
            let query = UsageQuery {
                level: UsageLevel::Tenant,
                tenant_id: None,
                first_day: 10,
                last_day: 11,
                limit: 1,
                cursor: Some(broken.to_owned()),
            };
            let error = config.daily_usage(&query).await.expect_err("the cursor is refused");
            assert_eq!(error.kind(), StorageErrorKind::InvalidInput);
        }
    }

    async fn the_history_of_a_day_is_counted_again_and_added_up(store) {
        let config = &store.config;
        let of = |tenant_id, domain_id, bytes| DomainBytes { tenant_id, domain_id, bytes };
        let first = [of(TENANT_A, Some(SHOP), 1), of(TENANT_A, None, 2)];
        let recounted = [of(TENANT_A, Some(SHOP), 10), of(TENANT_B, Some(BLOG), 4)];
        for (day, usage) in [(10, &first), (10, &recounted), (11, &first)] {
            config.replace_history_usage(day, usage).await.expect("the usage is saved");
        }

        let (nobody, of_b): (&[Uuid], &[Uuid]) = (&[], &[TENANT_B]);
        for (tenant_ids, first_day, expected) in [
            (None, 10, vec![of(TENANT_A, None, 2), of(TENANT_A, Some(SHOP), 11), of(TENANT_B, Some(BLOG), 4)]),
            (None, 11, vec![of(TENANT_A, None, 2), of(TENANT_A, Some(SHOP), 1)]),
            (Some(of_b), 10, vec![of(TENANT_B, Some(BLOG), 4)]),
            (Some(nobody), 10, Vec::new()),
        ] {
            assert_eq!(config.history_usage(tenant_ids, first_day).await.expect("readable"), expected);
        }
    }

    async fn old_usage_is_forgotten(store) {
        let (config, today) = (&store.config, instants::day_number(START));
        let options = StorageOptions::default();
        let (reported, counted) = (i64::from(options.retention.usage_days), i64::from(options.content.retention_days));
        for day in [today - reported - 1, today - reported, today] {
            config.save_usage_snapshots(&a_day_of_usage(day)).await.expect("the usage is saved");
        }

        let history = [DomainBytes { tenant_id: TENANT_A, domain_id: None, bytes: 1 }];
        for day in [today - counted - 1, today - counted, today] {
            config.replace_history_usage(day, &history).await.expect("the usage is saved");
        }

        store.maintenance.run(START).await.expect("the maintenance runs");
        let query = UsageQuery {
            level: UsageLevel::Tenant,
            tenant_id: Some(TENANT_A),
            first_day: 0,
            last_day: today,
            limit: 10,
            cursor: None,
        };
        let kept = config.daily_usage(&query).await.expect("the usage is readable").items;
        let days: Vec<_> = kept.iter().map(|usage| usage.day).collect();
        assert_eq!(days, [today - reported, today]);
        assert_eq!(only(config.history_usage(None, 0).await.expect("readable")).bytes, 2);
    }

    async fn mailboxes_are_counted_and_listed_with_the_deleted_ones(store) {
        let config = &store.config;
        add_domain(&store, "example.com", TENANT_A).await;
        let anna = add_mailbox(&store, "anna@example.com", &[]).await;
        let bert = add_mailbox(&store, "bert@example.com", &[]).await;
        config.delete_mailbox(bert.id, START).await.expect("the mailbox is deleted");
        let ids = |found: Vec<Mailbox>| found.into_iter().map(|mailbox| mailbox.id).collect::<Vec<_>>();
        let mut everyone = vec![anna.id, bert.id];
        everyone.sort();
        let listed = config.mailboxes_after(Some(TENANT_A), None, Uuid::nil(), 10).await.expect("readable");
        assert_eq!(ids(listed), everyone);
        let next = config.mailboxes_after(None, Some(anna.domain_id), everyone[0], 10).await.expect("readable");
        assert_eq!(ids(next), everyone[1..]);
        let elsewhere = config.mailboxes_after(None, Some(ids::new_id()), Uuid::nil(), 10).await.expect("readable");
        assert!(elsewhere.is_empty());
        let named = config.mailboxes_with_ids(&[bert.id, ids::new_id()]).await.expect("readable");
        assert_eq!(ids(named), [bert.id]);
        assert_eq!(config.mailbox_counts(&[TENANT_A, TENANT_B]).await.expect("readable"), [(TENANT_A, 2)]);
    }
}
