use eggmail_core::clock::SystemClock;
use eggmail_storage::Storage;
use eggmail_storage::records::DashboardRole;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::offline_storage::OfflineStorage;
use super::options::{take_value, take_word};
use super::{Console, Exit, Outcome, Refusal, load_settings};
use crate::security::dashboard_accounts::NewAccount;
use crate::settings::layers::SettingInputs;

const USAGE: &str = "Usage: mta admin create --user NAME [--role admin|tenant] [--tenant SLUG] --password-file FILE";
const NEEDS: &str =
    "Needs --user, a password from --password-file (or MTA_ADMIN_PASSWORD) and --role admin|tenant.";
const PASSWORD_VARIABLE: &str = "MTA_ADMIN_PASSWORD";
const WHEN_IN_USE: &str = "Stop the server first, or use Dashboard:BootstrapAdminPasswordFile / the API (POST \
                           /api/v1/admin/users).";

struct AccountRequest {
    user_name: String,
    password: Zeroizing<String>,
    role: DashboardRole,
    tenant_slug: Option<String>,
}

pub async fn run(mut inputs: SettingInputs, console: &mut Console<'_>) -> Outcome {
    if take_word(&mut inputs.arguments, &["create"]).is_none() {
        return Err(Refusal::usage(USAGE));
    }

    let request = AccountRequest::take_from(&mut inputs).ok_or_else(|| Refusal::usage(NEEDS))?;
    let opened = OfflineStorage::open(load_settings(&inputs)?, WHEN_IN_USE).await?;
    let created = create(&opened.storage, &request).await;
    opened.storage.close().await;
    let role = if request.role == DashboardRole::Admin { "admin" } else { "tenant" };
    console.say(format_args!("created {role} '{}'", created?));
    Ok(Exit::Success)
}

impl AccountRequest {
    fn take_from(inputs: &mut SettingInputs) -> Option<Self> {
        let arguments = &mut inputs.arguments;
        let user_name = take_value(arguments, "--user");
        let role = take_value(arguments, "--role");
        let tenant_slug = take_value(arguments, "--tenant");
        let password = match take_value(arguments, "--password-file") {
            Some(file) => std::fs::read_to_string(file).ok().map(|text| text.trim().to_owned()),
            None => inputs.environment.get(PASSWORD_VARIABLE).cloned(),
        };
        let role = match role.as_deref() {
            None | Some("admin") => DashboardRole::Admin,
            Some("tenant") => DashboardRole::Tenant,
            Some(_) => return None,
        };
        Some(Self {
            user_name: user_name.filter(|name| !name.trim().is_empty())?,
            password: Zeroizing::new(password.filter(|password| !password.is_empty())?),
            role,
            tenant_slug,
        })
    }
}

async fn create(storage: &Storage, request: &AccountRequest) -> Outcome<String> {
    let account = NewAccount {
        role: request.role,
        tenant_id: tenant_of(storage, request).await?,
        ..NewAccount::administrator(&request.user_name, &request.password)
    };
    if let Some(problem) = account.problem() {
        return Err(Refusal::usage(problem));
    }

    match account.create(&storage.config, &SystemClock).await {
        Ok(user) => Ok(user.user_name),
        Err(error) if error.is_conflict() => {
            Err(Refusal::failed(format!("The user name '{}' is already taken.", request.user_name)))
        }
        Err(error) => Err(error.into()),
    }
}

async fn tenant_of(storage: &Storage, request: &AccountRequest) -> Outcome<Option<Uuid>> {
    if request.role == DashboardRole::Admin {
        return Ok(None);
    }

    let tenant = match &request.tenant_slug {
        Some(slug) => storage.config.tenant_by_slug(slug).await?,
        None => None,
    };
    let tenant =
        tenant.ok_or_else(|| Refusal::usage("A tenant user needs --tenant with the slug of an existing tenant."))?;
    Ok(Some(tenant.id))
}
