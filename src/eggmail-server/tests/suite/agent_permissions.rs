use std::slice;

use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::MailboxPermission;
use serde_json::json;

use crate::agent_rig::{ACTIVITY, AGENTS, with_members};
use crate::api_mail::{ANNA, MailRig, has_reason};
use crate::api_rig::texts_of;
use crate::stores::{HOUR, SECOND, only};

on_both_stores! {
    async fn a_connection_is_shown_with_its_permissions_and_its_key_once(store) {
        let rig = MailRig::with_agents(store).await;
        let created = rig.anna.post(AGENTS, rig.grant(json!({ "name": " Assistant " }))).await.is_created();
        let key = created.string("key").to_owned();
        assert!(key.starts_with("egmk_"));
        let place = format!("{AGENTS}/{}", created.id());
        assert_eq!(created.header("Location"), Some(place.as_str()));
        let expected = json!({
            "id": created.id(),
            "name": "Assistant",
            "mailboxIds": [ids::compact(rig.mailbox.id)],
            "canDraft": false,
            "canOrganize": false,
            "sending": "never",
            "recipients": "known_contacts",
            "allowedRecipients": [],
            "dailySendLimit": 20,
            "sentToday": 0,
            "client": null,
            "createdAt": "2026-10-12T12:30:00.000Z",
            "lastUsedAt": null,
        });
        let listed = rig.anna.get(AGENTS).await.is_ok();
        assert_eq!(listed.items(), slice::from_ref(&expected));
        let mut with_key = expected;
        with_key["key"] = json!(key);
        assert_eq!(created.json, with_key);
        assert!(!rig.logged().iter().any(|line| line.contains(&key)), "a key never reaches the log");
    }

    async fn a_change_leaves_out_what_stays(store) {
        let rig = MailRig::with_agents(store).await;
        let agent = rig.agent(json!({ "canDraft": true, "dailySendLimit": 5 })).await;
        let path = format!("{AGENTS}/{}", agent.id);
        let change = json!({
            "name": "Shop",
            "sending": "with_approval",
            "recipients": "list",
            "allowedRecipients": ["@Bücher.example", "LAN@Customer.example", "lan@customer.example"],
        });
        let changed = rig.anna.patch(&path, change).await.is_ok();
        assert_eq!((changed.string("name"), changed.string("sending")), ("Shop", "with_approval"));
        assert_eq!((&changed["canDraft"], &changed["dailySendLimit"]), (&json!(true), &json!(5)));
        assert_eq!(changed["allowedRecipients"], json!(["@xn--bcher-kva.example", "lan@customer.example"]));
        let kept = rig.anna.patch(&path, json!({})).await.is_ok();
        assert_eq!(kept.json, changed.json);
        assert_eq!(rig.anna.get(AGENTS).await.is_ok().items(), [changed.json]);
        let open = json!({ "recipients": "anyone", "allowedRecipients": [] });
        let changed = rig.anna.patch(&path, open).await.is_ok();
        assert_eq!((changed.string("recipients"), &changed["allowedRecipients"]), ("anyone", &json!([])));
    }

    async fn an_unclear_permission_is_refused_and_changes_nothing(store) {
        let rig = MailRig::with_agents(store).await;
        let agent = rig.agent(json!({})).await;
        let path = format!("{AGENTS}/{}", agent.id);
        let of_others = rig.open_mailbox(&rig.acme, "ben@example.com", &[]).await;
        let of_others = ids::compact(of_others.id);
        let many: Vec<_> = (0..101).map(|number| format!("x{number}@a.example")).collect();
        for (members, field) in [
            (json!({ "name": "" }), "name"),
            (json!({ "name": "x".repeat(101) }), "name"),
            (json!({ "name": "a\u{202e}b" }), "name"),
            (json!({ "mailboxIds": [] }), "mailboxIds"),
            (json!({ "mailboxIds": [of_others] }), "mailboxIds[0]"),
            (json!({ "sending": "always" }), "sending"),
            (json!({ "recipients": "friends" }), "recipients"),
            (json!({ "recipients": "list" }), "allowedRecipients"),
            (json!({ "recipients": "list", "allowedRecipients": [] }), "allowedRecipients"),
            (json!({ "allowedRecipients": many }), "allowedRecipients"),
            (json!({ "allowedRecipients": ["lan"] }), "allowedRecipients[0]"),
            (json!({ "allowedRecipients": ["@"] }), "allowedRecipients[0]"),
            (json!({ "allowedRecipients": ["a@b.example", "@a b"] }), "allowedRecipients[1]"),
            (json!({ "dailySendLimit": 0 }), "dailySendLimit"),
            (json!({ "dailySendLimit": 1001 }), "dailySendLimit"),
            (json!({ "canDelete": true }), "canDelete"),
        ] {
            rig.anna.patch(&path, members.clone()).await.is_invalid(&[field]);
            rig.anna.post(AGENTS, rig.grant(members)).await.is_invalid(&[field]);
        }

        rig.anna.post(AGENTS, json!({})).await.is_invalid(&["name", "mailboxIds"]);
        let kept = only(rig.anna.get(AGENTS).await.is_ok().items().to_vec());
        assert_eq!((&kept["name"], &kept["sending"]), (&json!("Assistant"), &json!("never")));
    }

    async fn connections_belong_to_one_person(store) {
        let rig = MailRig::with_agents(store).await;
        let agent = rig.agent(json!({})).await;
        agent.call("search_messages", json!({})).await.is_done();
        let path = format!("{AGENTS}/{}", agent.id);
        let ben = rig.member("ben", MailboxPermission::Manage).await;
        assert!(ben.get(AGENTS).await.is_ok().items().is_empty());
        ben.patch(&path, json!({ "sending": "direct" })).await.is_problem(ErrorCode::NotFound);
        ben.delete(&path).await.is_problem(ErrorCode::NotFound);
        ben.get(&format!("{ACTIVITY}?agentId={}", agent.id)).await.is_problem(ErrorCode::NotFound);
        assert_eq!(rig.activities().await.len(), 1);
        assert_eq!(agent.client.tool_names().await.len(), 5);
    }

    async fn an_ended_connection_is_gone_but_what_it_did_can_be_read(store) {
        let rig = MailRig::with_agents(store).await;
        let agent = rig.agent(json!({})).await;
        agent.call("search_messages", json!({ "query": "x" })).await.is_done();
        rig.end(&agent).await;
        assert!(rig.anna.get(AGENTS).await.is_ok().items().is_empty());
        let path = format!("{AGENTS}/{}", agent.id);
        rig.anna.delete(&path).await.is_problem(ErrorCode::NotFound);
        rig.anna.patch(&path, json!({})).await.is_problem(ErrorCode::NotFound);
        let activity = rig.anna.get(&format!("{ACTIVITY}?agentId={}", agent.id)).await.is_ok();
        assert_eq!(texts_of(activity.items(), "action"), ["search_messages"]);
    }

    async fn activity_comes_newest_first_and_as_much_as_asked(store) {
        let rig = MailRig::with_agents(store).await;
        let agents = [rig.agent(json!({})).await, rig.agent(json!({})).await];
        for query in ["one", "two", "three"] {
            for agent in &agents {
                rig.clock.advance(SECOND);
                agent.call("search_messages", json!({ "query": query })).await.is_done();
            }
        }

        let latest = rig.anna.get(&format!("{ACTIVITY}?limit=3")).await.is_ok();
        let queries: Vec<_> = latest.items().iter().map(|activity| activity["detail"]["query"].clone()).collect();
        assert_eq!(queries, [json!("three"), json!("three"), json!("two")]);
        let of_one = rig.anna.get(&format!("{ACTIVITY}?agentId={}", agents[0].id)).await.is_ok();
        assert_eq!(of_one.items().len(), 3);
        for (query, field) in [("limit=0", "limit"), ("limit=201", "limit"), ("agentId=x", "agentId")] {
            rig.anna.get(&format!("{ACTIVITY}?{query}")).await.is_invalid(&[field]);
        }
    }
}

on_sqlite_store! {
    async fn an_access_token_ends_connections_but_makes_none(store) {
        let rig = MailRig::with_agents(store).await;
        let agent = rig.agent(json!({})).await;
        let path = format!("{AGENTS}/{}", agent.id);
        let app = rig.token_of("anna").await;
        has_reason(app.post(AGENTS, rig.grant(json!({}))).await, ErrorCode::Forbidden, "sign_in_required");
        has_reason(app.patch(&path, json!({})).await, ErrorCode::Forbidden, "sign_in_required");
        assert_eq!(app.get(AGENTS).await.is_ok().items().len(), 1);
        app.delete(&path).await.has_no_content();
        agent.client.is_no_agent().await;
    }

    async fn a_person_has_a_limited_number_of_connections(store) {
        let rig = MailRig::with_agents(store).await;
        for _ in 0..50 {
            rig.agent(json!({})).await;
        }

        let refused = rig.anna.post(AGENTS, rig.grant(json!({}))).await;
        has_reason(refused, ErrorCode::Conflict, "too_many_agents");
    }

    async fn a_change_of_the_person_ends_their_connections(store) {
        let rig = MailRig::with_agents(store).await;
        let agent = rig.agent(json!({})).await;
        rig.clock.advance(HOUR);
        let path = format!("/api/v1/admin/users/{}", ids::compact(rig.user("anna").await.id));
        let root = rig.signed_in("root").await;
        root.patch(&path, json!({ "enabled": false })).await.is_ok();
        agent.client.is_no_agent().await;
        root.patch(&path, json!({ "enabled": true })).await.is_ok();
        root.patch(&path, json!({ "tenantId": ids::compact(rig.globex.id) })).await.is_ok();
        agent.client.is_no_agent().await;
        let anna = rig.signed_in("anna").await;
        assert!(anna.get(AGENTS).await.is_ok().items().is_empty());
        let grant = with_members(json!({ "name": "x" }), json!({ "mailboxIds": [ids::compact(rig.mailbox.id)] }));
        anna.post(AGENTS, grant).await.is_invalid(&["mailboxIds[0]"]);
        let shown = rig.config.mailbox_by_address(ANNA).await.expect("the mailbox is readable");
        assert_eq!(shown.map(|mailbox| mailbox.id), Some(rig.mailbox.id));
    }
}
