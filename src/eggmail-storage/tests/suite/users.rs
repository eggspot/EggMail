use std::slice;
use std::time::Duration;

use eggmail_core::ids;
use eggmail_storage::records::{
    AgentConnection, AppPassword, DashboardRole, DashboardSession, DashboardUser, DashboardUserChange,
    DashboardUserRemoval, DashboardUserUpdate, EndedSessions, ExternalLogin, MailboxMember, MailboxPermission,
    UserAccessToken,
};
use uuid::Uuid;

use crate::configuration::add_domain;
use crate::harness::{HOUR, MINUTE, START, TENANT_A, TENANT_B, TestStore, only, together};
use crate::mailboxes::{add_mailbox, connection};

pub(crate) fn user(name: &str, role: DashboardRole) -> DashboardUser {
    DashboardUser {
        id: ids::new_id(),
        user_name: name.to_owned(),
        password_hash: "stored-hash".to_owned(),
        role,
        tenant_id: (role != DashboardRole::Admin).then_some(TENANT_A),
        enabled: true,
        created_at: START,
        external_id: None,
        display_name: None,
        scopes: None,
        has_second_factor: false,
    }
}

async fn save(store: &TestStore, user: &DashboardUser) {
    store.config.upsert_dashboard_user(user).await.expect("the user is saved");
}

pub(crate) async fn add_user(store: &TestStore, name: &str, role: DashboardRole) -> DashboardUser {
    let user = user(name, role);
    save(store, &user).await;
    user
}

pub(crate) fn session(user_id: Uuid, number: u8, lifetime: Duration) -> DashboardSession {
    DashboardSession {
        id_hash: vec![number; 32],
        user_id,
        csrf_token: format!("csrf-{number}"),
        created_at: START,
        last_seen_at: START,
        expires_at: START + lifetime,
        is_remembered: number.is_multiple_of(2),
        address: None,
        program: None,
        signed_in_by: "password".to_owned(),
    }
}

async fn add_session(store: &TestStore, user_id: Uuid, number: u8, lifetime: Duration) -> DashboardSession {
    let session = session(user_id, number, lifetime);
    store.config.add_dashboard_session(&session).await.expect("the session is saved");
    session
}

async fn has_session(store: &TestStore, session: &DashboardSession) -> bool {
    store.config.find_dashboard_session(&session.id_hash).await.expect("the sessions are readable").is_some()
}

async fn users(store: &TestStore) -> Vec<DashboardUser> {
    store.config.dashboard_users().await.expect("the users are readable")
}

async fn update(store: &TestStore, id: Uuid, change: DashboardUserChange, ended: EndedSessions) -> DashboardUserUpdate {
    store.config.update_dashboard_user(id, &change, &ended).await.expect("the change is answered")
}

async fn remove(store: &TestStore, id: Uuid) -> DashboardUserRemoval {
    store.config.delete_dashboard_user(id, false).await.expect("the removal is answered")
}

fn enabled(enabled: bool) -> DashboardUserChange {
    DashboardUserChange { enabled: Some(enabled), ..DashboardUserChange::default() }
}

on_every_store! {
    async fn users_are_found_whatever_the_case_of_their_name(store) {
        let admin = add_user(&store, "Admin", DashboardRole::Admin).await;
        let jane = DashboardUser { tenant_id: Some(TENANT_B), ..user("jane@acme.test", DashboardRole::Member) };
        let jane = DashboardUser { external_id: Some("person-7".to_owned()), ..jane };
        save(&store, &jane).await;
        let admin = DashboardUser { user_name: "admin".to_owned(), ..admin };
        let config = &store.config;
        assert_eq!(config.find_dashboard_user("ADMIN").await.expect("readable"), Some(admin.clone()));
        assert_eq!(config.dashboard_user(jane.id).await.expect("readable"), Some(jane.clone()));
        assert_eq!(config.dashboard_user(ids::new_id()).await.expect("readable"), None);
        assert_eq!(config.find_dashboard_user("nobody").await.expect("readable"), None);
        assert_eq!(config.dashboard_users_of_tenant(TENANT_B).await.expect("readable"), slice::from_ref(&jane));
        for (tenant_id, expected) in [(TENANT_B, Some(jane.clone())), (TENANT_A, None)] {
            let found = config.dashboard_user_by_external_id(tenant_id, "person-7").await;
            assert_eq!(found.expect("readable"), expected);
        }

        assert_eq!(users(&store).await, [admin, jane]);
    }

    async fn a_saved_user_replaces_the_stored_one_and_names_are_unique(store) {
        let sam = add_user(&store, "sam", DashboardRole::Tenant).await;
        let changed = DashboardUser {
            enabled: false,
            password_hash: "new-hash".to_owned(),
            role: DashboardRole::Admin,
            tenant_id: None,
            ..sam
        };
        save(&store, &changed).await;
        let twin = store.config.upsert_dashboard_user(&user("SAM", DashboardRole::Tenant)).await;
        assert!(twin.expect_err("the name is taken").is_conflict());
        assert_eq!(users(&store).await, [changed]);
    }

    async fn a_session_is_found_touched_and_deleted_by_its_digest(store) {
        let config = &store.config;
        let user_id = add_user(&store, "pat", DashboardRole::Tenant).await.id;
        let saved = add_session(&store, user_id, 1, HOUR).await;
        assert!(config.add_dashboard_session(&saved).await.expect_err("the digest is taken").is_conflict());
        assert!(!has_session(&store, &session(user_id, 2, HOUR)).await);
        config.touch_dashboard_session(&saved.id_hash, START + 7 * MINUTE).await.expect("the session is touched");
        let expected = DashboardSession { last_seen_at: START + 7 * MINUTE, ..saved.clone() };
        assert_eq!(config.find_dashboard_session(&saved.id_hash).await.expect("readable"), Some(expected));
        for expected in [true, false] {
            let deleted = config.delete_dashboard_session(&saved.id_hash).await;
            assert_eq!(deleted.expect("the change is answered"), expected);
        }

        assert!(!has_session(&store, &saved).await);
    }

    async fn expired_sessions_are_purged_and_a_user_can_be_signed_out_everywhere(store) {
        let alpha = add_user(&store, "alpha", DashboardRole::Tenant).await.id;
        let bravo = add_user(&store, "bravo", DashboardRole::Tenant).await.id;
        let short = add_session(&store, alpha, 1, 5 * MINUTE).await;
        let long = add_session(&store, alpha, 2, 5 * HOUR).await;
        let other = add_session(&store, bravo, 3, 5 * HOUR).await;
        let expired = store.config.delete_expired_dashboard_sessions(START + 5 * MINUTE).await;
        assert_eq!(expired.expect("sessions are purged"), 1);
        assert!(!has_session(&store, &short).await && has_session(&store, &long).await);
        let signed_out = store.config.delete_dashboard_sessions_of_user(alpha).await;
        assert_eq!(signed_out.expect("sessions are ended"), 1);
        assert!(!has_session(&store, &long).await && has_session(&store, &other).await);
    }

    async fn a_deleted_user_takes_everything_of_theirs_along(store) {
        let config = &store.config;
        let gone = add_user(&store, "gone", DashboardRole::Member).await.id;
        let stays = add_user(&store, "stays", DashboardRole::Member).await.id;
        for (user_id, number) in [(gone, 1), (stays, 2)] {
            add_session(&store, user_id, number, HOUR).await;
            config.add_access_token(&access_token(user_id, number)).await.expect("the token is saved");
            config.add_app_password(&app_password(user_id, number)).await.expect("the password is saved");
            config.replace_external_login(&login(user_id, &format!("subject-{number}"))).await.expect("linked");
        }

        assert_eq!(remove(&store, gone).await, DashboardUserRemoval::Removed);
        assert_eq!(remove(&store, gone).await, DashboardUserRemoval::NotFound);
        for (user_id, number, is_kept) in [(gone, 1, false), (stays, 2, true)] {
            assert_eq!(has_session(&store, &session(user_id, number, HOUR)).await, is_kept);
            let digest = [number; 32];
            assert_eq!(config.find_access_token(&digest).await.expect("readable").is_some(), is_kept);
            assert_eq!(config.find_app_password(&digest).await.expect("readable").is_some(), is_kept);
            assert_eq!(!config.external_logins(user_id).await.expect("readable").is_empty(), is_kept);
        }
    }

    async fn an_update_changes_the_stored_row_and_ends_the_other_sessions(store) {
        let guarded = add_user(&store, "guarded", DashboardRole::Tenant).await;
        let foreign = add_user(&store, "foreign", DashboardRole::Tenant).await;
        let kept = add_session(&store, guarded.id, 1, HOUR).await;
        let dropped = add_session(&store, guarded.id, 2, HOUR).await;
        let of_other = add_session(&store, foreign.id, 3, HOUR).await;
        let disabled = DashboardUser { enabled: false, ..guarded.clone() };
        let ended = EndedSessions::AllExcept(kept.id_hash.clone());
        let updated = update(&store, guarded.id, enabled(false), ended).await;
        assert_eq!(updated, DashboardUserUpdate::Applied(disabled.clone()));
        assert_eq!(store.config.dashboard_user(guarded.id).await.expect("readable"), Some(disabled));
        assert!(has_session(&store, &kept).await && !has_session(&store, &dropped).await);

        let updated = update(&store, guarded.id, enabled(true), EndedSessions::None).await;
        assert_eq!(updated, DashboardUserUpdate::Applied(guarded.clone()));
        assert!(has_session(&store, &kept).await);
        update(&store, guarded.id, DashboardUserChange::default(), EndedSessions::All).await;
        assert!(!has_session(&store, &kept).await && has_session(&store, &of_other).await);
    }

    async fn a_change_that_no_longer_fits_the_stored_user_changes_nothing(store) {
        let sam = add_user(&store, "sam", DashboardRole::Tenant).await;
        let boss = add_user(&store, "boss", DashboardRole::Admin).await;
        let saved = add_session(&store, sam.id, 1, HOUR).await;
        let new_password = |verified: &str| DashboardUserChange {
            password_hash: Some("new-hash".to_owned()),
            only_if_password_hash: Some(verified.to_owned()),
            ..DashboardUserChange::default()
        };
        let to_tenant = DashboardUserChange { role: Some(DashboardRole::Tenant), ..DashboardUserChange::default() };
        for (id, change) in [(sam.id, new_password("another-hash")), (boss.id, to_tenant)] {
            let refused = update(&store, id, change, EndedSessions::All).await;
            assert_eq!(refused, DashboardUserUpdate::ChangedMeanwhile);
        }

        assert!(has_session(&store, &saved).await);
        assert_eq!(users(&store).await, [boss, sam.clone()]);
        let updated = update(&store, sam.id, new_password(&sam.password_hash), EndedSessions::All).await;
        let expected = DashboardUser { password_hash: "new-hash".to_owned(), ..sam };
        assert_eq!(updated, DashboardUserUpdate::Applied(expected));
    }

    async fn an_administrator_never_belongs_to_a_tenant(store) {
        let sam = add_user(&store, "sam", DashboardRole::Tenant).await;
        let promoted = DashboardUserChange { role: Some(DashboardRole::Admin), ..DashboardUserChange::default() };
        let moved = DashboardUserChange { tenant_id: Some(TENANT_B), ..DashboardUserChange::default() };
        let expected = DashboardUser { role: DashboardRole::Admin, tenant_id: None, ..sam.clone() };
        for change in [promoted, moved] {
            let updated = update(&store, sam.id, change, EndedSessions::None).await;
            assert_eq!(updated, DashboardUserUpdate::Applied(expected.clone()));
        }
    }

    async fn an_external_id_is_set_cleared_and_unique_in_its_tenant(store) {
        let anna = add_user(&store, "anna", DashboardRole::Member).await;
        let bert = add_user(&store, "bert", DashboardRole::Member).await;
        let named = |external_id: Option<&str>| DashboardUserChange {
            external_id: Some(external_id.map(str::to_owned)),
            ..DashboardUserChange::default()
        };
        update(&store, anna.id, named(Some("person-1")), EndedSessions::None).await;
        update(&store, anna.id, enabled(true), EndedSessions::None).await;
        let found = store.config.dashboard_user_by_external_id(TENANT_A, "person-1").await.expect("readable");
        assert_eq!(found.map(|user| user.id), Some(anna.id));
        let taken = store.config.update_dashboard_user(bert.id, &named(Some("person-1")), &EndedSessions::None).await;
        assert!(taken.expect_err("the external id is taken").is_conflict());
        update(&store, anna.id, named(None), EndedSessions::None).await;
        assert_eq!(store.config.dashboard_user_by_external_id(TENANT_A, "person-1").await.expect("readable"), None);
    }

    async fn whoever_leaves_a_tenant_loses_every_way_into_its_mail(store) {
        add_domain(&store, "example.com", TENANT_A).await;
        let config = &store.config;
        let mailbox_id = add_mailbox(&store, "sales@example.com", &[]).await.id;
        let moved = DashboardUserChange { tenant_id: Some(TENANT_B), ..DashboardUserChange::default() };
        let promoted = DashboardUserChange { role: Some(DashboardRole::Admin), ..DashboardUserChange::default() };
        for (number, (change, is_kept)) in (1..).zip([(enabled(true), true), (moved, false), (promoted, false)]) {
            let user_id = add_user(&store, &format!("person-{number}"), DashboardRole::Member).await.id;
            let member =
                MailboxMember { mailbox_id, user_id, permission: MailboxPermission::Read, created_at: START };
            let agent = AgentConnection {
                key_hash: Some(vec![number; 32]),
                refresh_token_hash: Some(vec![number; 32]),
                ..connection(user_id, "Assistant")
            };
            config.set_mailbox_member(&member).await.expect("the member is saved");
            config.add_access_token(&access_token(user_id, number)).await.expect("the token is saved");
            config.add_app_password(&app_password(user_id, number)).await.expect("the password is saved");
            config.upsert_agent_connection(&agent).await.expect("the connection is saved");
            let subject = format!("subject-{number}");
            config.replace_external_login(&login(user_id, &subject)).await.expect("the login is linked");

            let updated = update(&store, user_id, change, EndedSessions::None).await;
            assert!(matches!(updated, DashboardUserUpdate::Applied(_)));
            let left = [
                config.mailbox_permission(mailbox_id, user_id).await.expect("readable").is_some(),
                config.find_access_token(&[number; 32]).await.expect("readable").is_some(),
                !config.app_passwords(user_id).await.expect("readable").is_empty(),
                !config.agent_connections(user_id).await.expect("readable").is_empty(),
                !config.external_logins(user_id).await.expect("readable").is_empty(),
            ];
            assert_eq!(left, [is_kept; 5], "person {number}");
        }
    }

    async fn an_unknown_user_is_neither_changed_nor_created(store) {
        let updated = update(&store, ids::new_id(), enabled(false), EndedSessions::All).await;
        assert_eq!(updated, DashboardUserUpdate::NotFound);
        assert_eq!(remove(&store, ids::new_id()).await, DashboardUserRemoval::NotFound);
        assert!(users(&store).await.is_empty());
    }

    async fn the_last_enabled_admin_stays(store) {
        let first = add_user(&store, "first-admin", DashboardRole::Admin).await.id;
        let tenant_user = add_user(&store, "a-tenant-user", DashboardRole::Tenant).await.id;
        let saved = add_session(&store, first, 1, HOUR).await;
        let demoted = DashboardUserChange {
            role: Some(DashboardRole::Tenant),
            tenant_id: Some(TENANT_A),
            ..DashboardUserChange::default()
        };
        for change in [enabled(false), demoted] {
            let refused = update(&store, first, change, EndedSessions::All).await;
            assert_eq!(refused, DashboardUserUpdate::WouldRemoveLastAdmin);
        }

        assert_eq!(remove(&store, first).await, DashboardUserRemoval::WouldRemoveLastAdmin);
        assert!(has_session(&store, &saved).await);
        let new_password =
            DashboardUserChange { password_hash: Some("p2".to_owned()), ..DashboardUserChange::default() };
        for (id, change) in [(first, new_password), (tenant_user, enabled(false))] {
            let updated = update(&store, id, change, EndedSessions::None).await;
            assert!(matches!(updated, DashboardUserUpdate::Applied(_)));
        }

        let second = DashboardUser { enabled: false, ..user("second-admin", DashboardRole::Admin) };
        save(&store, &second).await;
        assert_eq!(remove(&store, first).await, DashboardUserRemoval::WouldRemoveLastAdmin);
        for (id, is_enabled) in [(second.id, true), (first, false)] {
            let updated = update(&store, id, enabled(is_enabled), EndedSessions::All).await;
            assert!(matches!(updated, DashboardUserUpdate::Applied(_)));
        }

        assert!(!has_session(&store, &saved).await);
        assert_eq!(remove(&store, second.id).await, DashboardUserRemoval::WouldRemoveLastAdmin);
        assert_eq!(remove(&store, first).await, DashboardUserRemoval::Removed);
        assert_eq!(remove(&store, second.id).await, DashboardUserRemoval::WouldRemoveLastAdmin);
    }

    async fn two_admins_cannot_remove_each_other_at_once(store) {
        let first = add_user(&store, "race-a", DashboardRole::Admin).await;
        let second = add_user(&store, "race-b", DashboardRole::Admin).await;
        for _ in 0..10 {
            let disable = |id| update(&store, id, enabled(false), EndedSessions::All);
            let results = Box::pin(together([first.id, second.id].map(disable))).await;
            let refused = results.iter().filter(|result| **result == DashboardUserUpdate::WouldRemoveLastAdmin);
            assert_eq!(refused.count(), 1);
            assert_eq!(users(&store).await.iter().filter(|user| user.enabled).count(), 1);
            save(&store, &first).await;
            save(&store, &second).await;
        }

        let removals = together([first.id, second.id].map(|id| remove(&store, id))).await;
        assert!(removals.contains(&DashboardUserRemoval::Removed));
        assert!(removals.contains(&DashboardUserRemoval::WouldRemoveLastAdmin));
        assert_eq!(users(&store).await.len(), 1);
    }

    async fn a_session_is_added_only_for_the_user_a_sign_in_verified(store) {
        let verified = add_user(&store, "signs.in", DashboardRole::Tenant).await;
        let add = async |number| {
            let session = session(verified.id, number, HOUR);
            let is_added = store.config.add_dashboard_session_of_verified_user(&session, &verified).await;
            assert_eq!(has_session(&store, &session).await, *is_added.as_ref().expect("the sign-in is answered"));
            is_added.expect("the sign-in is answered")
        };
        assert!(add(1).await);
        for (number, changed) in (2..).zip([
            DashboardUser { password_hash: "other-hash".to_owned(), ..verified.clone() },
            DashboardUser { role: DashboardRole::Admin, tenant_id: None, ..verified.clone() },
            DashboardUser { tenant_id: Some(TENANT_B), ..verified.clone() },
            DashboardUser { enabled: false, ..verified.clone() },
        ]) {
            save(&store, &changed).await;
            assert!(!add(number).await, "{changed:?}");
        }

        save(&store, &verified).await;
        assert!(add(6).await);
        assert_eq!(remove(&store, verified.id).await, DashboardUserRemoval::Removed);
        assert!(!add(7).await);
    }

    async fn an_external_login_belongs_to_one_user_and_is_replaced_per_provider(store) {
        let config = &store.config;
        let first = add_user(&store, "first", DashboardRole::Member).await.id;
        let second = add_user(&store, "second", DashboardRole::Member).await.id;
        for subject in ["old", "new"] {
            config.replace_external_login(&login(first, subject)).await.expect("the login is linked");
        }

        assert_eq!(only(config.external_logins(first).await.expect("readable")), login(first, "new"));
        assert_eq!(config.find_external_login("accounts", "old").await.expect("readable"), None);
        assert_eq!(config.find_external_login("accounts", "new").await.expect("readable"), Some(login(first, "new")));
        let taken = config.replace_external_login(&login(second, "new")).await;
        assert!(taken.expect_err("the subject is linked to another user").is_conflict());
        for expected in [true, false] {
            let deleted = config.delete_external_login(first, "accounts").await;
            assert_eq!(deleted.expect("the change is answered"), expected);
        }
    }

    async fn access_tokens_expire_and_end_with_their_user(store) {
        let config = &store.config;
        let user_id = add_user(&store, "caller", DashboardRole::Member).await.id;
        let short = UserAccessToken { expires_at: START + MINUTE, ..access_token(user_id, 1) };
        let long = access_token(user_id, 2);
        let last = access_token(user_id, 3);
        for token in [&short, &long, &last] {
            config.add_access_token(token).await.expect("the token is saved");
        }

        assert_eq!(config.find_access_token(&long.token_hash).await.expect("readable"), Some(long.clone()));
        assert_eq!(config.delete_expired_access_tokens(START + MINUTE).await.expect("tokens are purged"), 1);
        assert_eq!(config.find_access_token(&short.token_hash).await.expect("readable"), None);
        for expected in [true, false] {
            let deleted = config.delete_access_token(&long.token_hash).await;
            assert_eq!(deleted.expect("the change is answered"), expected);
        }

        assert_eq!(config.delete_access_tokens_of_user(user_id).await.expect("tokens are ended"), 1);
    }

    async fn an_app_password_is_deleted_only_by_its_user(store) {
        let config = &store.config;
        let owner = add_user(&store, "owner", DashboardRole::Member).await.id;
        let phone = app_password(owner, 1);
        config.add_app_password(&phone).await.expect("the password is saved");
        config.touch_app_password(phone.id, START + HOUR).await.expect("the password is touched");
        let used = AppPassword { last_used_at: Some(START + HOUR), ..phone.clone() };
        assert_eq!(config.app_passwords(owner).await.expect("readable"), slice::from_ref(&used));
        assert_eq!(config.find_app_password(&phone.password_hash).await.expect("readable"), Some(used));
        for (user_id, expected) in [(ids::new_id(), false), (owner, true), (owner, false)] {
            let deleted = config.delete_app_password(user_id, phone.id).await;
            assert_eq!(deleted.expect("the change is answered"), expected);
        }
    }
}

pub(crate) fn login(user_id: Uuid, subject: &str) -> ExternalLogin {
    ExternalLogin { provider: "accounts".to_owned(), subject: subject.to_owned(), user_id, created_at: START }
}

pub(crate) fn access_token(user_id: Uuid, number: u8) -> UserAccessToken {
    UserAccessToken {
        token_hash: vec![number; 32],
        user_id,
        agent_connection_id: None,
        audience: None,
        created_at: START,
        expires_at: START + HOUR,
    }
}

pub(crate) fn app_password(user_id: Uuid, number: u8) -> AppPassword {
    AppPassword {
        id: ids::new_id(),
        user_id,
        name: "Phone".to_owned(),
        password_hash: vec![number; 32],
        created_at: START,
        last_used_at: None,
    }
}
