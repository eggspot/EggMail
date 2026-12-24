use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use eggmail_core::ids;
use eggmail_core::log::LogLevel;
use eggmail_core::secrets::SecretPurpose;
use eggmail_storage::records::{MailImportSource, Mailbox, MailboxPermission, MailboxStatus};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{NewImport, add, check_account, check_enabled, import_named, mailbox_to_fill, not_possible_now, restart};
use crate::api::answers::{self, Answer};
use crate::api::call::Call;
use crate::api::errors::ApiError;
use crate::api::external_sign_in::redirect;
use crate::api::query::parse_id;
use crate::api::sessions::{ATTEMPT_SECONDS, AttemptCookie, cookie_value};
use crate::api::{Api, LOG_SOURCE};
use crate::imports::connector::MailAccount;
use crate::imports::microsoft::MicrosoftSignIn;
use crate::imports::progress::ImportProgress;
use crate::oidc::OidcError;
use crate::oidc::attempt::{LocalPage, SignInAttempt};

const COOKIE: AttemptCookie = AttemptCookie { name: "eggmail_mail_import", path: "/mail/imports/microsoft" };
const MAIL_PAGE: &str = "/mail/";
const DONE: &str = "import";
const PROBLEM: &str = "importError";
const EXPIRED: &str = "expired";
const DECLINED: &str = "declined";
const REFUSED: &str = "refused";
const UNAVAILABLE: &str = "unavailable";
const NOT_POSSIBLE: &str = "not_possible";

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SignInRequest {
    return_to: Option<String>,
    import_id: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SignInAnswer {
    authorization_url: String,
}

#[derive(Serialize, Deserialize)]
struct WaitingImport {
    attempt: String,
    user_id: Uuid,
    mailbox_id: Uuid,
    import_id: Option<Uuid>,
    expires_at: i64,
}

impl WaitingImport {
    fn to_cookie(&self, api: &Api) -> Result<String, ApiError> {
        let json = serde_json::to_vec(self).map_err(ApiError::failed)?;
        Ok(URL_SAFE_NO_PAD.encode(api.secrets.protect(&json, SecretPurpose::ImportConnection)?))
    }

    fn of_cookie(api: &Api, cookie: &str) -> Option<Self> {
        let protected = URL_SAFE_NO_PAD.decode(cookie).ok()?;
        let json = api.secrets.unprotect(&protected, SecretPurpose::ImportConnection).ok()?;
        let waiting: Self = serde_json::from_slice(&json).ok()?;
        (waiting.expires_at > api.clock.now().unix_timestamp()).then_some(waiting)
    }
}

pub async fn start(call: Call) -> Answer {
    let person = call.person_signed_in().await?;
    let open = mailbox_to_fill(&call).await?;
    let request = call.read::<SignInRequest>().await?;
    let microsoft = microsoft_of(&call.api)?;
    let page = LocalPage::parse(request.return_to.as_deref().unwrap_or(MAIL_PAGE));
    let page = page.ok_or_else(|| ApiError::invalid("returnTo", "Must be the path of a page of this server."))?;
    let import_id = match &request.import_id {
        Some(id) => Some(import_named(&call.api, &open.mailbox, parse_id(id)).await?.id),
        None => None,
    };
    let attempt = SignInAttempt::new(page, false, None);
    let waiting = WaitingImport {
        attempt: attempt.to_cookie(),
        user_id: person.user_id,
        mailbox_id: open.mailbox.id,
        import_id,
        expires_at: call.api.clock.now().unix_timestamp() + i64::from(ATTEMPT_SECONDS),
    };
    let cookie = call.api.sessions.attempt_cookie(call.client, COOKIE, &waiting.to_cookie(&call.api)?);
    let mut answer = answers::ok(&SignInAnswer { authorization_url: microsoft.authorization_url(&attempt).into() })?;
    answer.headers_mut().append(http::header::SET_COOKIE, cookie);
    Ok(answer)
}

pub async fn finish(call: Call) -> Answer {
    check_enabled(&call.api)?;
    let microsoft = microsoft_of(&call.api)?;
    let forgotten = call.api.sessions.attempt_cookie(call.client, COOKIE, "");
    let waiting = cookie_value(call.headers(), COOKIE.name);
    let waiting = waiting.and_then(|cookie| WaitingImport::of_cookie(&call.api, cookie));
    let attempt = waiting.as_ref().and_then(|waiting| SignInAttempt::of_cookie(&waiting.attempt));
    let (Some(waiting), Some(attempt)) = (waiting, attempt) else {
        let page = LocalPage::parse(MAIL_PAGE).unwrap_or_default();
        return redirect(&page.with_query(PROBLEM, EXPIRED), vec![forgotten]);
    };
    let page = attempt.page();
    let location = match import_of(&call, microsoft, &waiting, &attempt).await {
        Ok(id) => page.with_query(DONE, &ids::compact(id)),
        Err(problem) => page.with_query(PROBLEM, &problem),
    };
    redirect(&location, vec![forgotten])
}

fn microsoft_of(api: &Api) -> Result<&MicrosoftSignIn, ApiError> {
    let microsoft = api.imports.connector().microsoft.as_ref();
    microsoft.ok_or_else(|| ApiError::not_found("Importing from Microsoft is not set up."))
}

async fn import_of(
    call: &Call,
    microsoft: &MicrosoftSignIn,
    waiting: &WaitingImport,
    attempt: &SignInAttempt,
) -> Result<Uuid, String> {
    let query = call.query();
    if !query.value("state").is_some_and(|state| attempt.is_state(state)) {
        return Err(EXPIRED.to_owned());
    }

    let code = query.value("code").ok_or(DECLINED)?;
    let account = microsoft.account_of(code, attempt).await.map_err(|error| {
        call.api.log.write(LogLevel::Warning, LOG_SOURCE, "a sign-in to Microsoft failed", Some(&error));
        let problem = if matches!(error, OidcError::Refused(_)) { REFUSED } else { UNAVAILABLE };
        problem.to_owned()
    })?;
    let name = account.user_name.clone();
    let refresh_token = account.refresh_token.to_string();
    let account = MailAccount::Microsoft { user_name: account.user_name, refresh_token };
    save(&call.api, waiting, name, account).await.map_err(|error| {
        let reason = error.extensions.get("reason").and_then(|reason| reason.as_str());
        let problem = reason.unwrap_or(NOT_POSSIBLE).to_owned();
        call.api.log.write(LogLevel::Warning, LOG_SOURCE, &format!("no import from Microsoft: {problem}"), None);
        problem
    })
}

async fn save(api: &Api, waiting: &WaitingImport, name: String, account: MailAccount) -> Result<Uuid, ApiError> {
    let mailbox = mailbox_of(api, waiting).await?;
    check_account(api, waiting.user_id, &account).await?;
    let Some(id) = waiting.import_id else {
        let progress = ImportProgress::default();
        let import = NewImport { source: MailImportSource::Microsoft, name, account: Some(account), progress };
        return Ok(add(api, mailbox.id, waiting.user_id, import).await?.id);
    };
    let import = import_named(api, &mailbox, Some(id)).await?;
    let is_same_account = import.source == MailImportSource::Microsoft && import.source_name == name;
    if !is_same_account {
        return Err(ApiError::conflict("This is another Microsoft account.").reason("another_account"));
    }

    if restart(api, &import, &account).await? { Ok(id) } else { Err(not_possible_now()) }
}

async fn mailbox_of(api: &Api, waiting: &WaitingImport) -> Result<Mailbox, ApiError> {
    let config = &api.storage.config;
    let refused = || ApiError::forbidden("The mailbox cannot be changed.").reason("permission_missing");
    let user = config.dashboard_user(waiting.user_id).await?.ok_or_else(refused)?;
    let permission = config.mailbox_permission(waiting.mailbox_id, user.id).await?.ok_or_else(refused)?;
    let mailbox = config.mailbox(waiting.mailbox_id).await?.ok_or_else(refused)?;
    let is_open = api.sessions.may_sign_in(&user).await?
        && user.tenant_id == Some(mailbox.tenant_id)
        && permission.includes(MailboxPermission::Send)
        && mailbox.status == MailboxStatus::Active
        && api.mail_gate.is_open();
    if is_open { Ok(mailbox) } else { Err(refused()) }
}
