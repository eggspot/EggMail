use eggmail_core::ids;
use eggmail_storage::records::{
    ActorKind, AuditEntry, AuditQuery, Collection, CollectionAccess, CollectionItem, CollectionKind, CollectionShare,
    CompanyRule, DashboardRole, DashboardUserChange, DashboardUserRemoval, DmarcObservation, DmarcReport,
    DmarcReportRow, EndedSessions, GroupWriters, IdentityProvider, ItemCondition, ItemStoreResult, LegalHold,
    MailFolderRole, MailGroup, MailGroupMember, MailLabel, MailQuery, MailRule, MailTemplate, MailTimer, MailTimerKind,
    MailboxPreference, PendingSignIn, PushSubscription, RecoveryCode, RuleDirection, SecondFactor, SecondFactorKind,
    SenderRule, SendingAddress, UserPreference,
};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::configuration::{add_domain, tenant};
use crate::harness::{DAY, HOUR, MINUTE, START, TENANT_A, TENANT_B, TestStore, only, together};
use crate::mail::TestMailbox;
use crate::mailboxes::add_mailbox;
use crate::users::add_user;

pub(crate) fn second_factor(user_id: Uuid, number: u8) -> SecondFactor {
    SecondFactor {
        id: ids::new_id(),
        user_id,
        kind: SecondFactorKind::Passkey,
        name: "Khóa".to_owned(),
        secret_protected: Some(vec![number; 20]),
        credential: Some(vec![number; 16]),
        public_key: Some(vec![number; 77]),
        sign_count: 0,
        last_step: 0,
        created_at: START,
        last_used_at: None,
    }
}

pub(crate) fn recovery_code(user_id: Uuid, number: u8) -> RecoveryCode {
    RecoveryCode { code_hash: vec![number; 32], user_id, created_at: START }
}

pub(crate) fn identity_provider(tenant_id: Uuid) -> IdentityProvider {
    IdentityProvider {
        tenant_id,
        name: "Acme".to_owned(),
        issuer: "https://id.example".to_owned(),
        client_id: "mail".to_owned(),
        client_secret_protected: Some(vec![1, 2, 3]),
        links_by_address: true,
        enabled: true,
        created_at: START,
        changed_at: START,
    }
}

pub(crate) fn audit_entry(tenant_id: Option<Uuid>, action: &str, at: OffsetDateTime) -> AuditEntry {
    AuditEntry {
        id: ids::new_id_at(at),
        at,
        tenant_id,
        actor_kind: ActorKind::Person,
        actor_id: Some(ids::new_id()),
        actor_name: "Ánh".to_owned(),
        address: Some("192.0.2.1".to_owned()),
        action: action.to_owned(),
        object_kind: "person".to_owned(),
        object_key: Some("42".to_owned()),
        object_name: Some("ben".to_owned()),
        detail_json: r#"{"role":"member"}"#.to_owned(),
    }
}

pub(crate) fn sender_rule(mailbox_id: Option<Uuid>, pattern: &str, is_trusted: bool) -> SenderRule {
    SenderRule {
        id: ids::new_id(),
        tenant_id: TENANT_A,
        mailbox_id,
        pattern: pattern.to_owned(),
        is_trusted,
        created_at: START,
    }
}

pub(crate) fn company_rule(name: &str, order: i64) -> CompanyRule {
    CompanyRule {
        id: ids::new_id(),
        tenant_id: TENANT_A,
        order,
        name: name.to_owned(),
        enabled: true,
        direction: RuleDirection::Outgoing,
        rule_json: r#"{"actions":[]}"#.to_owned(),
        changed_at: START,
    }
}

pub(crate) fn mail_group(domain_id: Uuid, address: &str) -> MailGroup {
    MailGroup {
        id: ids::new_id(),
        tenant_id: TENANT_A,
        domain_id,
        address: address.to_owned(),
        name: "Đội".to_owned(),
        who_may_write: GroupWriters::Company,
        is_moderated: false,
        external_id: None,
        created_at: START,
    }
}

pub(crate) fn member_of(group: &MailGroup, address: &str) -> MailGroupMember {
    MailGroupMember { group_id: group.id, address: address.to_owned(), is_moderator: true, created_at: START }
}

pub(crate) fn legal_hold(mailbox_ids: Vec<Uuid>) -> LegalHold {
    LegalHold {
        id: ids::new_id(),
        tenant_id: TENANT_A,
        name: "Case 7".to_owned(),
        mailbox_ids,
        created_by: "alice".to_owned(),
        created_at: START,
        released_at: None,
    }
}

pub(crate) fn dmarc_report(domain_id: Uuid, name: &str) -> (DmarcReport, Vec<DmarcReportRow>) {
    let id = ids::new_id();
    let report = DmarcReport {
        id,
        tenant_id: TENANT_A,
        domain_id,
        reporter: "big.example".to_owned(),
        report_name: name.to_owned(),
        begins_at: START - DAY,
        ends_at: START,
        policy_json: "{}".to_owned(),
        received_at: START,
    };
    let row = |position, source: &str, count, passed: bool| DmarcReportRow {
        dmarc_report_id: id,
        position,
        source: source.to_owned(),
        message_count: count,
        disposition: if passed { "none" } else { "reject" }.to_owned(),
        dkim: if passed { "pass" } else { "fail" }.to_owned(),
        spf: "fail".to_owned(),
        header_from: "example.com".to_owned(),
    };
    (report, vec![row(0, "192.0.2.1", 7, true), row(1, "198.51.100.1", 2, false)])
}

pub(crate) fn dmarc_observation(day: i64, source: &str, message_count: i64) -> DmarcObservation {
    DmarcObservation {
        day,
        policy_domain: "sender.example".to_owned(),
        source: source.to_owned(),
        header_from: "sender.example".to_owned(),
        envelope_from: "sender.example".to_owned(),
        disposition: "none".to_owned(),
        dkim: "pass".to_owned(),
        spf: "fail".to_owned(),
        policy_json: "{}".to_owned(),
        message_count,
    }
}

pub(crate) fn push_subscription(user_id: Uuid, number: u8) -> PushSubscription {
    PushSubscription {
        id: ids::new_id(),
        user_id,
        endpoint: format!("https://push.example/{number}"),
        client_key: vec![4; 65],
        auth_secret: vec![number; 16],
        program: "Firefox".to_owned(),
        created_at: START + MINUTE * u32::from(number),
    }
}

pub(crate) fn user_preference(user_id: Uuid) -> UserPreference {
    UserPreference { user_id, value_json: r#"{"undoSeconds":10}"#.to_owned(), changed_at: START }
}

pub(crate) fn sending_address(address: &str) -> SendingAddress {
    SendingAddress {
        id: ids::new_id(),
        name: "Second".to_owned(),
        address: address.to_owned(),
        host_name: "out2.example.com".to_owned(),
        enabled: true,
        created_at: START,
    }
}

pub(crate) fn collection(user_id: Uuid, kind: CollectionKind) -> Collection {
    Collection {
        id: ids::new_id(),
        user_id,
        kind,
        name: "Lịch".to_owned(),
        color: Some("teal".to_owned()),
        change_sequence: 0,
        created_at: START,
    }
}

pub(crate) fn share(collection: &Collection, user_id: Uuid, can_write: bool) -> CollectionShare {
    CollectionShare { collection_id: collection.id, user_id, can_write, created_at: START }
}

pub(crate) fn collection_item(collection: &Collection, name: &str, starts_at: OffsetDateTime) -> CollectionItem {
    CollectionItem {
        collection_id: collection.id,
        id: ids::new_id(),
        name: name.to_owned(),
        uid: format!("uid-of-{name}"),
        content: "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n".to_owned(),
        starts_at: Some(starts_at),
        ends_at: Some(starts_at + HOUR),
        is_recurring: false,
        search_text: format!("Họp {name}"),
        change_sequence: 0,
        deleted_at: None,
    }
}

pub(crate) fn mail_rule(mailbox_id: Uuid, name: &str, order: i64) -> MailRule {
    MailRule {
        mailbox_id,
        id: ids::new_id(),
        order,
        name: name.to_owned(),
        enabled: true,
        rule_json: "{}".to_owned(),
        changed_at: START,
    }
}

pub(crate) fn mailbox_preference(mailbox_id: Uuid) -> MailboxPreference {
    MailboxPreference {
        mailbox_id,
        auto_reply_json: Some(r#"{"isOn":true}"#.to_owned()),
        forward_json: None,
        changed_at: START,
    }
}

pub(crate) fn mail_label(mailbox_id: Uuid, name: &str) -> MailLabel {
    let keyword = format!("$label-{}", name.to_lowercase());
    MailLabel { mailbox_id, id: ids::new_id(), name: name.to_owned(), color: "red".to_owned(), keyword }
}

pub(crate) fn mail_template(mailbox_id: Uuid) -> MailTemplate {
    MailTemplate {
        mailbox_id,
        id: ids::new_id(),
        name: "Cảm ơn".to_owned(),
        subject: "Thanks".to_owned(),
        html: "<p>Thanks</p>".to_owned(),
        changed_at: START,
    }
}

pub(crate) fn mail_timer(mailbox_id: Uuid, message_id: Uuid, due_at: OffsetDateTime) -> MailTimer {
    MailTimer {
        mailbox_id,
        message_id,
        kind: MailTimerKind::Snooze,
        due_at,
        user_id: ids::new_id(),
        return_folder_id: Some(ids::new_id()),
    }
}

fn pending(user_id: Uuid, number: u8) -> PendingSignIn {
    PendingSignIn {
        token_hash: vec![number; 32],
        user_id: Some(user_id),
        challenge: vec![number; 32],
        is_remembered: true,
        expires_at: START + 10 * MINUTE,
    }
}

async fn stored_item(store: &TestStore, item: &CollectionItem, condition: ItemCondition) -> CollectionItem {
    match store.config.put_item(item, condition).await.expect("the item is answered") {
        ItemStoreResult::Stored(item) => item,
        other => panic!("the item is not stored: {other:?}"),
    }
}

on_every_store! {
    async fn a_second_factor_is_used_forward_only(store) {
        let config = &store.config;
        let user = add_user(&store, "anna", DashboardRole::Member).await;
        let factor = second_factor(user.id, 1);
        config.add_second_factor(&factor, &[recovery_code(user.id, 1), recovery_code(user.id, 2)]).await.expect("saved");
        assert_eq!(config.second_factors(user.id).await.expect("readable"), std::slice::from_ref(&factor));
        assert!(config.dashboard_user(user.id).await.expect("readable").expect("the user").has_second_factor);
        let again = SecondFactor { id: ids::new_id(), ..factor.clone() };
        assert!(config.add_second_factor(&again, &[]).await.expect_err("the credential is taken").is_conflict());

        for (step, is_new) in [(5, true), (5, false), (4, false), (6, true)] {
            let used = config.use_authenticator_step(factor.id, step, START).await.expect("answered");
            assert_eq!(used, is_new, "{step}");
        }
        for (count, is_new) in [(0, true), (0, true), (3, true), (3, false), (0, false)] {
            assert_eq!(config.use_passkey(factor.id, count, START).await.expect("answered"), is_new, "{count}");
        }

        let code = vec![1; 32];
        assert!(!config.use_recovery_code(ids::new_id(), &code).await.expect("answered"));
        let uses = together((0..4).map(|_| config.use_recovery_code(user.id, &code))).await;
        assert_eq!(uses.into_iter().filter(|used| *used.as_ref().expect("answered")).count(), 1);
        assert_eq!(config.recovery_codes_left(user.id).await.expect("readable"), 1);
        assert!(config.delete_second_factor(user.id, factor.id).await.expect("answered"));
        assert_eq!(config.recovery_codes_left(user.id).await.expect("readable"), 0);
        assert!(!config.dashboard_user(user.id).await.expect("readable").expect("the user").has_second_factor);
    }

    async fn a_waiting_sign_in_is_finished_once_and_ends(store) {
        let config = &store.config;
        let user = ids::new_id();
        config.add_pending_sign_in(&pending(user, 1), START).await.expect("saved");
        let found = config.pending_sign_in(&[1; 32], START).await.expect("readable");
        assert_eq!(found, Some(pending(user, 1)));
        assert!(config.pending_sign_in(&[1; 32], START + 10 * MINUTE).await.expect("readable").is_none());
        let finished = together((0..4).map(|_| config.finish_pending_sign_in(&[1; 32]))).await;
        assert_eq!(finished.into_iter().filter(|done| *done.as_ref().expect("answered")).count(), 1);
        config.add_pending_sign_in(&pending(user, 2), START).await.expect("saved");
        let later = PendingSignIn { expires_at: START + HOUR, ..pending(user, 3) };
        config.add_pending_sign_in(&later, START + 11 * MINUTE).await.expect("saved");
        assert!(config.pending_sign_in(&[2; 32], START).await.expect("readable").is_none(), "old ones are swept");
        assert!(config.pending_sign_in(&[3; 32], START).await.expect("readable").is_some());
    }

    async fn whoever_is_signed_out_everywhere_starts_the_sign_in_again(store) {
        let config = &store.config;
        let user = add_user(&store, "anna", DashboardRole::Member).await;
        let nothing = DashboardUserChange::default();
        for (ended, is_kept) in [
            (EndedSessions::None, true),
            (EndedSessions::All, false),
            (EndedSessions::AllExcept(vec![7; 32]), false),
        ] {
            config.add_pending_sign_in(&pending(user.id, 1), START).await.expect("saved");
            config.update_dashboard_user(user.id, &nothing, &ended).await.expect("changed");
            let waiting = config.pending_sign_in(&[1; 32], START).await.expect("readable");
            assert_eq!(waiting.is_some(), is_kept, "{ended:?}");
            config.finish_pending_sign_in(&[1; 32]).await.expect("answered");
        }
    }

    async fn audit_entries_are_filtered_paged_and_expire(store) {
        let config = &store.config;
        for number in 0..5_u32 {
            let action = if number % 2 == 0 { "people.add" } else { "people.remove" };
            config.add_audit_entry(&audit_entry(Some(TENANT_A), action, START + MINUTE * number)).await.expect("saved");
        }
        config.add_audit_entry(&audit_entry(Some(TENANT_B), "people.add", START)).await.expect("saved");
        config.add_audit_entry(&audit_entry(None, "tenants.add", START)).await.expect("saved");
        let mut query = AuditQuery { tenant_id: Some(TENANT_A), limit: 2, ..AuditQuery::default() };
        let mut found = Vec::new();
        loop {
            let page = config.audit_entries(&query).await.expect("readable");
            found.extend(page.items);
            query.cursor = page.next_cursor;
            if query.cursor.is_none() {
                break;
            }
        }
        assert_eq!(found.len(), 5);
        assert!(found.is_sorted_by(|newer, older| newer.at > older.at));
        let added = AuditQuery {
            tenant_id: Some(TENANT_A),
            action: Some("people.add".to_owned()),
            from: Some(START + MINUTE),
            limit: 50,
            ..AuditQuery::default()
        };
        assert_eq!(config.audit_entries(&added).await.expect("readable").items.len(), 2);
        assert_eq!(config.delete_audit_entries_before(Some(TENANT_A), START + 2 * MINUTE).await.expect("deleted"), 2);
        assert_eq!(store.rows_in("audit_entry").await, 5);
    }

    async fn groups_and_mailboxes_share_one_space_of_addresses(store) {
        let config = &store.config;
        config.upsert_tenant(&tenant(TENANT_A, "Acme")).await.expect("saved");
        let domain = add_domain(&store, "example.com", TENANT_A).await;
        let group = mail_group(domain.id, "team@example.com");
        let members = [member_of(&group, "anna@example.com"), member_of(&group, "lan@other.example")];
        config.set_mail_group(&group, Some(&members)).await.expect("saved");
        assert_eq!(config.mail_group_by_address("team@example.com").await.expect("readable").as_ref(), Some(&group));
        let mut kept = config.mail_group_members(group.id).await.expect("readable");
        kept.sort_by(|one, other| one.address.cmp(&other.address));
        assert_eq!(kept, members);
        let mailbox = crate::mailboxes::mailbox("team@example.com");
        assert!(config.add_mailbox(&mailbox, &[], &[]).await.expect_err("the address is taken").is_conflict());
        add_mailbox(&store, "anna@example.com", &["sales@example.com"]).await;
        for taken in ["anna@example.com", "sales@example.com"] {
            let other = mail_group(domain.id, taken);
            assert!(config.set_mail_group(&other, None).await.expect_err("the address is taken").is_conflict());
        }

        let renamed = MailGroup { address: "all@example.com".to_owned(), ..group.clone() };
        config.set_mail_group(&renamed, None).await.expect("saved");
        assert_eq!(config.mail_group_members(group.id).await.expect("readable").len(), 2, "members stay");
        assert!(config.mail_group_by_address("team@example.com").await.expect("readable").is_none());
        assert!(!config.delete_mail_group(TENANT_B, group.id).await.expect("answered"));
        assert!(config.delete_mail_group(TENANT_A, group.id).await.expect("answered"));
        assert_eq!(store.rows_in("mail_group_member").await, 0);
    }

    async fn rules_and_senders_belong_to_one_company_or_mailbox(store) {
        let config = &store.config;
        for (name, order) in [("second", 2), ("first", 1)] {
            config.set_company_rule(&company_rule(name, order)).await.expect("saved");
        }
        let rules = config.company_rules(TENANT_A).await.expect("readable");
        assert_eq!(rules.iter().map(|rule| rule.name.as_str()).collect::<Vec<_>>(), ["first", "second"]);
        assert!(config.company_rules(TENANT_B).await.expect("readable").is_empty());
        assert!(!config.delete_company_rule(TENANT_B, rules[0].id).await.expect("answered"));

        let mailbox = ids::new_id();
        let blocked = config.set_sender_rule(&sender_rule(None, "shop.example", false)).await.expect("saved");
        config.set_sender_rule(&sender_rule(Some(mailbox), "shop.example", true)).await.expect("saved");
        let changed = config.set_sender_rule(&sender_rule(None, "shop.example", true)).await.expect("saved");
        assert_eq!(changed.id, blocked.id, "one entry for one sender");
        assert!(only(config.sender_rules(TENANT_A, None).await.expect("readable")).is_trusted);
        assert_eq!(config.sender_rules_for(TENANT_A, mailbox).await.expect("readable").len(), 2);
        assert!(!config.delete_sender_rule(TENANT_A, Some(mailbox), blocked.id).await.expect("answered"));
        assert!(config.delete_sender_rule(TENANT_A, None, blocked.id).await.expect("answered"));
    }

    async fn reports_about_a_domain_are_added_up(store) {
        let config = &store.config;
        let domain = ids::new_id();
        let (report, rows) = dmarc_report(domain, "r-1");
        assert!(config.add_dmarc_report(&report, &rows).await.expect("saved"));
        let (twin, twin_rows) = dmarc_report(domain, "r-1");
        assert!(!config.add_dmarc_report(&twin, &twin_rows).await.expect("answered"), "the same report counts once");
        let (second, second_rows) = dmarc_report(domain, "r-2");
        assert!(config.add_dmarc_report(&second, &second_rows).await.expect("saved"));
        let sources = config.dmarc_sources(domain, START - 30 * DAY).await.expect("readable");
        let counts: Vec<_> = sources.iter().map(|each| (each.message_count, each.passed, each.refused)).collect();
        assert_eq!(counts, [(14, 14, 0), (4, 0, 4)]);
        assert_eq!(config.dmarc_report_rows(report.id).await.expect("readable"), rows);
        assert!(config.dmarc_report(ids::new_id(), report.id).await.expect("readable").is_none());
        config.delete_dmarc_reports_before(START + MINUTE).await.expect("deleted");
        assert_eq!(store.rows_in("dmarc_report_row").await, 0);
    }

    async fn what_was_received_is_counted_for_a_report(store) {
        let config = &store.config;
        for _ in 0..2 {
            let seen = [dmarc_observation(10, "192.0.2.1", 3), dmarc_observation(10, "192.0.2.2", 1)];
            config.count_dmarc_observations(&seen).await.expect("counted");
        }
        config.count_dmarc_observations(&[dmarc_observation(11, "192.0.2.1", 1)]).await.expect("counted");
        let domains = config.dmarc_domains_to_report(11).await.expect("readable");
        assert_eq!(domains, [(10, "sender.example".to_owned())]);
        let mut seen = config.dmarc_observations(10, "sender.example").await.expect("readable");
        seen.sort_by(|one, other| one.source.cmp(&other.source));
        assert_eq!(seen.iter().map(|each| each.message_count).collect::<Vec<_>>(), [6, 2]);
        assert_eq!(config.forget_dmarc_observations(10, "sender.example").await.expect("deleted"), 2);
        assert!(config.dmarc_domains_to_report(11).await.expect("readable").is_empty());
    }

    async fn a_collection_tells_what_changed(store) {
        let config = &store.config;
        let calendar = collection(ids::new_id(), CollectionKind::Calendar);
        config.set_collection(&calendar).await.expect("saved");
        let one = stored_item(&store, &collection_item(&calendar, "one.ics", START), ItemCondition::IfNew).await;
        let two = stored_item(&store, &collection_item(&calendar, "two.ics", START + DAY), ItemCondition::Always).await;
        let first = config.collection_changes(calendar.id, 0).await.expect("readable").expect("the calendar");
        assert_eq!((first.changed.len(), first.removed.len()), (2, 0));

        let same = CollectionItem { id: ids::new_id(), ..one.clone() };
        let refused = config.put_item(&same, ItemCondition::IfNew).await.expect("answered");
        assert_eq!(refused, ItemStoreResult::ConditionFailed);
        let copied = CollectionItem { id: ids::new_id(), name: "three.ics".to_owned(), ..one.clone() };
        let taken = config.put_item(&copied, ItemCondition::IfNew).await.expect("answered");
        assert_eq!(taken, ItemStoreResult::UidTaken("one.ics".to_owned()));
        let known = ItemCondition::IfUnchanged(one.change_sequence);
        let changed = stored_item(&store, &CollectionItem { content: "new".to_owned(), ..one.clone() }, known).await;
        assert_eq!(changed.id, one.id);
        assert_eq!(config.put_item(&one, known).await.expect("answered"), ItemStoreResult::ConditionFailed);
        let deleted = config.delete_item(calendar.id, "two.ics", ItemCondition::Always, START).await;
        assert_eq!(deleted.expect("answered"), Some(true));
        assert_eq!(config.delete_item(calendar.id, "two.ics", ItemCondition::Always, START).await.expect("ok"), None);
        let later = config.collection_changes(calendar.id, first.latest).await.expect("readable").expect("the calendar");
        assert_eq!((later.changed, later.removed), (vec![changed], vec!["two.ics".to_owned()]));
        assert!(config.collection_changes(calendar.id, later.latest + 1).await.expect("readable").is_none());
        let again = CollectionItem { id: ids::new_id(), ..two.clone() };
        assert_eq!(stored_item(&store, &again, ItemCondition::IfNew).await.id, two.id, "a name keeps its id");
    }

    async fn items_are_found_by_time_and_text(store) {
        let config = &store.config;
        let user = ids::new_id();
        let calendar = collection(user, CollectionKind::Calendar);
        config.set_collection(&calendar).await.expect("saved");
        for (name, day) in [("a.ics", 1), ("b.ics", 5), ("c.ics", 9)] {
            let item = collection_item(&calendar, name, START + DAY * day);
            stored_item(&store, &item, ItemCondition::Always).await;
        }
        let repeating = CollectionItem { is_recurring: true, ..collection_item(&calendar, "r.ics", START) };
        stored_item(&store, &repeating, ItemCondition::Always).await;
        let between = |from: u32, to: u32| config.items_between(std::slice::from_ref(&calendar.id), START + DAY * from, START + DAY * to);
        let names = |items: Vec<CollectionItem>| items.into_iter().map(|item| item.name).collect::<Vec<_>>();
        assert_eq!(names(between(4, 6).await.expect("readable")), ["r.ics", "b.ics"]);
        assert_eq!(names(between(20, 21).await.expect("readable")), ["r.ics"]);
        assert!(config.items_between(&[], START, START + DAY).await.expect("readable").is_empty());
        assert_eq!(names(config.search_items(&[calendar.id], "HỌP B", 10).await.expect("readable")), ["b.ics"]);
        assert!(config.search_items(&[calendar.id], "100%", 10).await.expect("readable").is_empty());
        assert_eq!(config.items_with_uid(user, "uid-of-b.ics").await.expect("readable").len(), 1);
        assert!(config.items_with_uid(ids::new_id(), "uid-of-b.ics").await.expect("readable").is_empty());
        assert!(!config.delete_collection(ids::new_id(), calendar.id).await.expect("answered"));
        assert!(config.delete_collection(user, calendar.id).await.expect("answered"));
        assert_eq!(store.rows_in("collection_item").await, 0);
    }

    async fn a_collection_is_shared_until_somebody_leaves(store) {
        let config = &store.config;
        let [anna, ben] = [add_user(&store, "anna", DashboardRole::Member).await.id, ids::new_id()];
        let carl = add_user(&store, "carl", DashboardRole::Member).await.id;
        let calendar = collection(anna, CollectionKind::Calendar);
        config.set_collection(&calendar).await.expect("saved");
        let item = stored_item(&store, &collection_item(&calendar, "a.ics", START), ItemCondition::Always).await;
        assert!(config.collection_item_by_id(ben, item.id).await.expect("readable").is_none());

        let shares = [share(&calendar, ben, true), share(&calendar, carl, false)];
        config.set_collection_shares(calendar.id, &shares).await.expect("saved");
        let access = async |user: Uuid| {
            let visible = config.visible_collection(user, calendar.id).await.expect("readable");
            visible.map(|visible| visible.access)
        };
        assert_eq!(access(anna).await, Some(CollectionAccess::Own));
        assert_eq!(access(ben).await, Some(CollectionAccess::Write));
        assert_eq!(access(carl).await, Some(CollectionAccess::Read));
        assert_eq!(access(ids::new_id()).await, None);
        let shared = config.shared_collections(ben, CollectionKind::Calendar).await.expect("readable");
        assert_eq!(only(shared).collection.id, calendar.id);
        assert!(config.shared_collections(ben, CollectionKind::Contacts).await.expect("readable").is_empty());
        assert!(config.shared_collections(anna, CollectionKind::Calendar).await.expect("readable").is_empty());
        assert!(config.collection_item_by_id(ben, item.id).await.expect("readable").is_some());
        assert!(config.items_with_uid(ben, &item.uid).await.expect("readable").is_empty(), "only their own");

        assert!(config.leave_collection(calendar.id, ben).await.expect("answered"));
        assert!(!config.leave_collection(calendar.id, ben).await.expect("answered"));
        assert_eq!(access(ben).await, None);
        assert_eq!(only(config.collection_shares(calendar.id).await.expect("readable")).user_id, carl);
        config.delete_dashboard_user(carl, false).await.expect("answered");
        assert_eq!(store.rows_in("collection_share").await, 0);
        config.set_collection_shares(calendar.id, &shares[..1]).await.expect("saved");
        assert!(config.delete_collection(anna, calendar.id).await.expect("answered"));
        assert_eq!(store.rows_in("collection_share").await, 0);
    }

    async fn everything_of_a_person_goes_with_them(store) {
        let config = &store.config;
        let user = add_user(&store, "anna", DashboardRole::Member).await;
        config.add_second_factor(&second_factor(user.id, 1), &[recovery_code(user.id, 1)]).await.expect("saved");
        config.add_pending_sign_in(&pending(user.id, 1), START).await.expect("saved");
        config.set_user_preference(&user_preference(user.id)).await.expect("saved");
        let contacts = collection(user.id, CollectionKind::Contacts);
        config.set_collection(&contacts).await.expect("saved");
        stored_item(&store, &collection_item(&contacts, "x.vcf", START), ItemCondition::Always).await;
        config.set_collection_shares(contacts.id, &[share(&contacts, ids::new_id(), true)]).await.expect("saved");
        for number in 0..5 {
            config.add_push_subscription(&push_subscription(user.id, number), 3).await.expect("saved");
        }
        assert_eq!(config.push_subscriptions(user.id).await.expect("readable").len(), 3, "the oldest make room");
        let removed = config.delete_dashboard_user(user.id, false).await.expect("answered");
        assert_eq!(removed, DashboardUserRemoval::Removed);
        assert!(config.pending_sign_in(&[1; 32], START).await.expect("readable").is_none());
        for table in [
            "second_factor", "recovery_code", "user_preference", "push_subscription", "collection",
            "collection_item", "collection_share",
        ] {
            assert_eq!(store.rows_in(table).await, 0, "{table}");
        }
    }

    async fn a_sending_address_is_chosen_and_forgotten(store) {
        let config = &store.config;
        config.upsert_tenant(&tenant(TENANT_A, "Acme")).await.expect("saved");
        let address = sending_address("192.0.2.9");
        config.set_sending_address(&address).await.expect("saved");
        assert!(config.set_sending_address(&sending_address("192.0.2.9")).await.expect_err("taken").is_conflict());
        assert!(config.set_tenant_sending_address(TENANT_A, Some(address.id)).await.expect("saved"));
        assert_eq!(config.tenants_with_a_sending_address().await.expect("readable"), [(TENANT_A, address.id)]);
        assert!(config.delete_sending_address(address.id).await.expect("answered"));
        assert!(config.tenants_with_a_sending_address().await.expect("readable").is_empty());
        let policy = r#"{"shortestPassword":12}"#;
        assert!(config.set_tenant_policy(TENANT_A, policy).await.expect("saved"));
        let kept = config.tenant(TENANT_A).await.expect("readable").expect("the tenant");
        assert_eq!((kept.policy_json.as_deref(), kept.sending_address_id), (Some(policy), None));
        assert_eq!(config.tenants_after(Uuid::nil(), 10).await.expect("readable").len(), 1);
    }

    async fn what_is_deleted_on_hold_is_kept_and_found(store) {
        let mailbox = TestMailbox::create(&store).await;
        store.mail.set_hold(mailbox.id, true).await.expect("saved");
        assert_eq!(store.mail.mailboxes_on_hold().await.expect("readable"), [mailbox.id]);
        let message = mailbox.add_one("Hợp đồng").await;
        mailbox.delete(&[message.id]).await;
        assert!(mailbox.existing(message.id).await.is_none());
        let query = |text: &str| MailQuery { text: Some(text.to_owned()), limit: 10, ..MailQuery::default() };
        let found = store.mail.held_messages(mailbox.id, &query("hop dong")).await.expect("readable");
        assert_eq!(only(found.items).id, message.id);
        assert!(store.mail.held_messages(mailbox.id, &query("invoice")).await.expect("readable").items.is_empty());
        assert!(store.mail.held_body(mailbox.id, message.id).await.expect("readable").is_some());
        assert!(store.mail.forget_held_step(mailbox.id, START).await.expect("answered"), "a hold keeps everything");
        assert_eq!(store.rows_in("held_message").await, 1);

        store.mail.set_hold(mailbox.id, false).await.expect("saved");
        assert_eq!(store.mail.mailboxes_with_released_mail(10).await.expect("readable"), [mailbox.id]);
        while !store.mail.forget_held_step(mailbox.id, START).await.expect("answered") {}
        for table in ["held_message", "mail_body"] {
            assert_eq!(store.rows_in(table).await, 0, "{table}");
        }
        let free = mailbox.add_one("Free").await;
        mailbox.delete(&[free.id]).await;
        assert_eq!(store.rows_in("held_message").await, 0);
    }

    async fn a_mailbox_keeps_its_own_rules_labels_and_timers(store) {
        let mailbox = TestMailbox::create(&store).await;
        let mail = &store.mail;
        for (name, order) in [("second", 2), ("first", 1)] {
            mail.set_rule(&mail_rule(mailbox.id, name, order)).await.expect("saved");
        }
        let rules = mail.rules(mailbox.id).await.expect("readable");
        assert_eq!(rules.iter().map(|rule| rule.name.as_str()).collect::<Vec<_>>(), ["first", "second"]);
        mail.set_preference(&mailbox_preference(mailbox.id)).await.expect("saved");
        assert_eq!(mail.preference(mailbox.id).await.expect("readable"), Some(mailbox_preference(mailbox.id)));
        mail.set_label(&mail_label(mailbox.id, "Money")).await.expect("saved");
        mail.set_template(&mail_template(mailbox.id)).await.expect("saved");
        assert!(mail.labels(ids::new_id()).await.expect("readable").is_empty());

        let asked = together((0..4).map(|_| mail.may_auto_reply(mailbox.id, "bob@example.org", START - DAY, START)));
        let allowed = asked.await.into_iter().filter(|may| *may.as_ref().expect("answered")).count();
        assert_eq!(allowed, 1, "one reply for one person");
        assert!(mail.may_auto_reply(mailbox.id, "bob@example.org", START + HOUR, START + 2 * HOUR).await.expect("ok"));
        mail.forget_auto_replies(mailbox.id).await.expect("deleted");
        assert!(mail.may_auto_reply(mailbox.id, "bob@example.org", START, START + 2 * HOUR).await.expect("ok"));

        let message = mailbox.add_one("Later").await;
        let folder = mail.ensure_role_folder(mailbox.id, MailFolderRole::Snoozed, START).await.expect("made");
        let same = mail.ensure_role_folder(mailbox.id, MailFolderRole::Snoozed, START).await.expect("found");
        assert_eq!(folder.id, same.id);
        let timer = mail_timer(mailbox.id, message.id, START + HOUR);
        mail.set_timers(&[timer]).await.expect("saved");
        mail.set_timers(&[MailTimer { due_at: START + 2 * HOUR, ..timer }]).await.expect("saved");
        assert!(mail.due_timers(START + HOUR).await.expect("readable").is_empty(), "a new time replaces the old one");
        assert_eq!(only(mail.due_timers(START + 2 * HOUR).await.expect("readable")).message_id, message.id);
        mailbox.delete(&[message.id]).await;
        assert!(mail.timers(mailbox.id).await.expect("readable").is_empty(), "a deleted message waits for nothing");
    }

    async fn holds_name_their_mailboxes(store) {
        let config = &store.config;
        let (one, other) = (ids::new_id(), ids::new_id());
        let hold = legal_hold(vec![one]);
        config.add_legal_hold(&hold).await.expect("saved");
        let active = only(config.active_legal_holds().await.expect("readable"));
        assert_eq!(active, hold);
        assert!(active.covers(TENANT_A, one) && !active.covers(TENANT_A, other) && !active.covers(TENANT_B, one));
        assert!(legal_hold(Vec::new()).covers(TENANT_A, other), "without mailboxes it covers all of them");
        assert!(!config.release_legal_hold(TENANT_B, hold.id, START).await.expect("answered"));
        assert!(config.release_legal_hold(TENANT_A, hold.id, START).await.expect("answered"));
        assert!(config.active_legal_holds().await.expect("readable").is_empty());
        assert_eq!(only(config.legal_holds(TENANT_A).await.expect("readable")).released_at, Some(START));
        config.set_identity_provider(&identity_provider(TENANT_A)).await.expect("saved");
        assert_eq!(config.identity_provider(TENANT_A).await.expect("readable"), Some(identity_provider(TENANT_A)));
        assert!(config.delete_identity_provider(TENANT_A).await.expect("answered"));
    }
}
