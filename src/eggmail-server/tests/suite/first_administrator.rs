use std::path::PathBuf;

use eggmail_core::LogLevel;
use eggmail_server::error::Result;
use eggmail_server::security::dashboard_accounts::{NewAccount, generate_password};
use eggmail_server::security::passwords;
use eggmail_server::settings::dashboard::FirstAdministratorSettings;
use eggmail_server::startup::first_administrator::{
    self, FirstAdministrator, NOTICE_END, NOTICE_START, RECOVERY_COMMAND, write_notice,
};
use eggmail_storage::records::{DashboardRole, DashboardUser};

use crate::settings_rig::Deployment;
use crate::stores::{START, TestStore, only, together};

const PASSWORD: &str = "correct horse battery";
const SHORT_PASSWORD: &str = "tooshort";
const SHORTEST_GENERATED_PASSWORD: usize = 20;

fn unset() -> FirstAdministratorSettings {
    FirstAdministratorSettings { user_name: "admin".to_owned(), password: None, password_file: None }
}

fn with_password(password: &str) -> FirstAdministratorSettings {
    FirstAdministratorSettings { password: Some(password.to_owned()), ..unset() }
}

fn with_file(file: PathBuf) -> FirstAdministratorSettings {
    FirstAdministratorSettings { password_file: Some(file), ..unset() }
}

async fn ensure(store: &TestStore, settings: &FirstAdministratorSettings) -> Result<FirstAdministrator> {
    first_administrator::ensure(settings, &store.config, &*store.clock, &*store.log).await
}

async fn problem(store: &TestStore, settings: &FirstAdministratorSettings) -> String {
    let refused = ensure(store, settings).await.expect_err("the settings are refused");
    assert!(accounts(store).await.iter().all(|account| account.role != DashboardRole::Admin));
    refused.to_string()
}

async fn accounts(store: &TestStore) -> Vec<DashboardUser> {
    store.config.dashboard_users().await.expect("the accounts are readable")
}

async fn generated(store: &TestStore) -> String {
    match ensure(store, &unset()).await.expect("an administrator is created") {
        FirstAdministrator::CreatedWithPassword(password) => password,
        other => panic!("a password is generated, not {other:?}"),
    }
}

on_both_stores! {
    async fn a_chosen_password_makes_an_administrator_who_can_sign_in(store) {
        let settings = FirstAdministratorSettings {
            user_name: " owner ".to_owned(),
            ..with_password(&format!(" {PASSWORD}\n"))
        };
        assert_eq!(ensure(&store, &settings).await.expect("the account is made"), FirstAdministrator::Created);
        let account = only(accounts(&store).await);
        assert_eq!((account.user_name.as_str(), account.role), ("owner", DashboardRole::Admin));
        assert_eq!((account.tenant_id, account.enabled, account.created_at), (None, true, START));
        assert!(passwords::verify(PASSWORD, &account.password_hash));
        assert!(!passwords::requires_change(&account.password_hash));
        let logged = store.logged();
        assert!(logged.iter().any(|line| line.contains("'owner'")), "{logged:?}");
        assert!(logged.iter().all(|line| !line.contains(PASSWORD)), "{logged:?}");
    }

    async fn a_generated_password_must_be_changed_and_is_never_logged(store) {
        let password = generated(&store).await;
        assert!(password.len() >= SHORTEST_GENERATED_PASSWORD);
        let account = only(accounts(&store).await);
        assert!(!account.password_hash.contains(&password));
        assert!(passwords::verify(&password, &account.password_hash));
        assert!(passwords::requires_change(&account.password_hash));
        let warnings = store.log.at(LogLevel::Warning);
        assert!(warnings.iter().any(|entry| entry.message.contains("GENERATED")));
        assert!(store.logged().iter().all(|line| !line.contains(&password)));
    }

    async fn an_administrator_who_exists_is_left_alone(store) {
        let password = generated(&store).await;
        let missing = store.directory().join("never-written.txt");
        for settings in [unset(), with_password(PASSWORD), with_password(SHORT_PASSWORD), with_file(missing)] {
            let outcome = ensure(&store, &settings).await.expect("nothing has to be done");
            assert_eq!(outcome, FirstAdministrator::AlreadyExists);
        }

        assert!(passwords::verify(&password, &only(accounts(&store).await).password_hash));
    }

    async fn an_administrator_under_another_name_is_enough(store) {
        let other = NewAccount::administrator("someone", PASSWORD);
        other.create(&store.config, &*store.clock).await.expect("the account is made");
        assert_eq!(ensure(&store, &unset()).await.expect("nothing to do"), FirstAdministrator::AlreadyExists);
        assert_eq!(only(accounts(&store).await).user_name, "someone");
    }

    async fn a_name_that_a_tenant_user_has_is_refused(store) {
        let tenant = store.add_tenant("Acme", START, true).await;
        let taken = NewAccount {
            role: DashboardRole::Tenant,
            tenant_id: Some(tenant.id),
            ..NewAccount::administrator("admin", PASSWORD)
        };
        taken.create(&store.config, &*store.clock).await.expect("the account is made");
        let problem = problem(&store, &unset()).await;
        assert!(problem.contains("'admin'") && problem.contains("EGGMAIL_ADMIN_USER"), "{problem}");
        assert_eq!(accounts(&store).await.len(), 1);
    }

    async fn replicas_that_start_together_make_one_administrator(store) {
        let (first, second) = (store.open_another().await, store.open_another().await);
        let settings = &unset();
        let starts = [&*store.storage, &first, &second].into_iter().map(|storage| {
            first_administrator::ensure(settings, &storage.config, &*store.clock, &*store.log)
        });
        let outcomes: Vec<_> = together(starts).await.into_iter().map(|outcome| outcome.expect("a start")).collect();
        let account = only(accounts(&store).await);
        let mut passwords_shown = Vec::new();
        for outcome in outcomes {
            match outcome {
                FirstAdministrator::CreatedWithPassword(password) => passwords_shown.push(password),
                other => assert_eq!(other, FirstAdministrator::AlreadyExists),
            }
        }

        assert!(passwords::verify(&only(passwords_shown), &account.password_hash));
        first.close().await;
        second.close().await;
    }
}

on_sqlite_store! {
    async fn a_password_file_is_trimmed(store) {
        let file = store.write_file("admin.txt", format!("  {PASSWORD}\r\n"));
        assert_eq!(ensure(&store, &with_file(file)).await.expect("a start"), FirstAdministrator::Created);
        assert!(passwords::verify(PASSWORD, &only(accounts(&store).await).password_hash));
    }

    async fn unusable_passwords_are_refused_without_being_repeated(store) {
        let short_file = store.write_file("short.txt", SHORT_PASSWORD);
        let blank_file = store.write_file("blank.txt", " \n");
        let both = FirstAdministratorSettings { password: Some(PASSWORD.to_owned()), ..with_file(short_file.clone()) };
        let cases = [
            (with_password(SHORT_PASSWORD), ["EGGMAIL_ADMIN_PASSWORD", "at least 10"]),
            (with_file(short_file), ["short.txt", "at least 10"]),
            (with_file(blank_file), ["blank.txt", "at least 10"]),
            (with_file(store.directory().to_owned()), ["EGGMAIL_ADMIN_PASSWORD_FILE", "cannot be read"]),
            (with_file(store.directory().join("missing.txt")), ["missing.txt", "cannot be read"]),
            (both, ["EGGMAIL_ADMIN_PASSWORD_FILE", "both set"]),
            (
                FirstAdministratorSettings { user_name: "two\nlines".to_owned(), ..unset() },
                ["EGGMAIL_ADMIN_USER", "control characters"],
            ),
        ];
        for (settings, parts) in cases {
            let problem = problem(&store, &settings).await;
            assert!(parts.iter().all(|part| problem.contains(part)), "{parts:?}: {problem}");
            assert!(!problem.contains(SHORT_PASSWORD) && !problem.contains(PASSWORD), "{problem}");
        }
    }

    async fn two_installations_get_different_passwords(store) {
        let password = generated(&store).await;
        assert_ne!(password, generate_password());
        assert_ne!(generate_password(), generate_password());
    }
}

#[test]
fn the_environment_names_the_first_administrator() {
    let settings =
        |variables: &[(&str, &str)]| Deployment::new().with_environment(variables).settings().first_administrator;
    let chosen = settings(&[("EGGMAIL_ADMIN_USER", "owner"), ("EGGMAIL_ADMIN_PASSWORD", PASSWORD)]);
    assert_eq!((chosen.user_name.as_str(), chosen.password.as_deref()), ("owner", Some(PASSWORD)));
    let blank = settings(&[("EGGMAIL_ADMIN_USER", " "), ("EGGMAIL_ADMIN_PASSWORD", "")]);
    assert_eq!((blank.user_name.as_str(), blank.password), ("admin", None));
    let file = settings(&[("EGGMAIL_ADMIN_PASSWORD_FILE", "/run/secrets/admin")]);
    assert_eq!(file.password_file, Some(PathBuf::from("/run/secrets/admin")));
}

#[test]
fn the_notice_shows_the_password_once_between_its_marks() {
    let mut output = Vec::new();
    write_notice(&mut output, "admin", PASSWORD, 9443).expect("memory is writable");
    let notice = String::from_utf8(output).expect("the notice is text");
    assert_eq!(notice.matches(PASSWORD).count(), 1);
    assert!(notice.contains("ONLY THIS ONCE") && notice.contains(":9443") && notice.contains(RECOVERY_COMMAND));
    let position = |part: &str| notice.find(part).unwrap_or_else(|| panic!("{part} is in the notice"));
    assert!(position(NOTICE_START) < position("user name: admin"));
    assert!(position(PASSWORD) < position(NOTICE_END));
}
