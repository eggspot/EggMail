pub mod answer;
pub mod microsoft;

use std::net::IpAddr;
use std::time::Duration;

use eggmail_core::log::LogLevel;
use eggmail_core::{host_names, ids};
use eggmail_storage::records::{
    MailImport, MailImportSource, MailImportState, Mailbox, MailboxPermission,
};
use serde::{Deserialize, Serialize};
use tokio::time::timeout;
use uuid::Uuid;

use self::answer::ImportAnswer;
use super::access::{OpenMailbox, full};
use crate::api::answers::{self, Answer, Listing};
use crate::api::call::Call;
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::sending::reserve;
use crate::api::text::is_name;
use crate::api::{Api, BASE_PATH, LOG_SOURCE};
use crate::imports::connector::{IMAP_PORT, IMAPS_PORT, MailAccount};
use crate::imports::files::{FilePart, PART_KEPT_OPEN, PartError, PartRefusal};
use crate::imports::problem::{Halt, ImportProblem};
use crate::imports::progress::{ImportProgress, ServerAddress};
use crate::imports::{Imports, PAUSED_FOR_AT_MOST};

const MOST_UNFINISHED: usize = 3;
const LONGEST_NAME: usize = 200;
const LONGEST_PASSWORD: usize = 500;
const LONGEST_FOLDER_NAME: usize = 255;
const LONGEST_FILE_NAME: usize = 500;
const LARGEST_FILE: usize = 1 << 40;
const NAME_OF_FILES: &str = "Files";
const TIME_TO_RECEIVE_A_PART: Duration = Duration::from_mins(10);

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct NewImportRequest {
    source: Option<String>,
    name: Option<String>,
    host: Option<String>,
    port: Option<u16>,
    security: Option<String>,
    user_name: Option<String>,
    password: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunAgainRequest {
    password: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportCapability {
    sources: Vec<&'static str>,
    part_bytes: u64,
}

pub fn capability(api: &Api) -> Option<ImportCapability> {
    api.settings().import.enabled.then(|| {
        let has_microsoft = api.imports.connector().microsoft.is_some();
        let microsoft = has_microsoft.then_some(MailImportSource::Microsoft);
        let sources = [Some(MailImportSource::Imap), microsoft, Some(MailImportSource::File)];
        let sources = sources.into_iter().flatten().map(MailImportSource::name).collect();
        ImportCapability { sources, part_bytes: api.imports.part_bytes() }
    })
}

pub async fn list(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let imports = call.api.storage.config.mail_imports(open.mailbox.id).await?;
    let items: Vec<_> = imports.iter().map(ImportAnswer::of).collect();
    answers::ok(&Listing { items, next_cursor: None })
}

pub async fn show(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    answers::ok(&ImportAnswer::of(&asked_import(&call, &open.mailbox).await?))
}

pub async fn create(call: Call) -> Answer {
    let open = mailbox_to_fill(&call).await?;
    let request = call.read::<NewImportRequest>().await?;
    let import = match request.source.as_deref().and_then(MailImportSource::of_name) {
        Some(MailImportSource::File) => add_files(&call.api, &open, request).await?,
        Some(MailImportSource::Imap) => add_account(&call.api, &open, request).await?,
        _ => return Err(ApiError::invalid("source", "Must be one of: imap, file.")),
    };
    let mailbox_id = ids::compact(open.mailbox.id);
    let place = format!("{BASE_PATH}/mail/mailboxes/{mailbox_id}/imports/{}", ids::compact(import.id));
    answers::created(&place, &ImportAnswer::of(&import))
}

async fn add_files(api: &Api, open: &OpenMailbox, request: NewImportRequest) -> Result<MailImport, ApiError> {
    let NewImportRequest { source: _, name, host, port, security, user_name, password } = request;
    let mut errors = FieldErrors::default();
    for (field, is_given) in [
        ("host", host.is_some()),
        ("port", port.is_some()),
        ("security", security.is_some()),
        ("userName", user_name.is_some()),
        ("password", password.is_some()),
    ] {
        if is_given {
            errors.add(field, "Files have no mail server.");
        }
    }

    let name = name.map_or_else(|| NAME_OF_FILES.to_owned(), |name| name.trim().to_owned());
    if !is_name(&name, LONGEST_NAME) {
        errors.add("name", format!("1 to {LONGEST_NAME} characters without control characters."));
    }

    errors.check()?;
    let import = NewImport {
        source: MailImportSource::File,
        name,
        account: None,
        progress: ImportProgress::default(),
    };
    add(api, open.mailbox.id, open.person.user_id, import).await
}

async fn add_account(api: &Api, open: &OpenMailbox, request: NewImportRequest) -> Result<MailImport, ApiError> {
    let mut errors = FieldErrors::default();
    if request.name.is_some() {
        errors.add("name", "An account is named by its user name.");
    }

    let host = request.host.unwrap_or_default();
    let address = || host.trim().parse::<IpAddr>().ok().map(|address| address.to_string());
    let host = host_names::normalize(&host).or_else(address);
    if host.is_none() {
        errors.add("host", "The name of the mail server, such as imap.example.com.");
    }

    let starts_unencrypted = match request.security.as_deref() {
        None => request.port == Some(IMAP_PORT),
        Some("tls") => false,
        Some("starttls") => true,
        Some(_) => {
            errors.add("security", "Must be one of: tls, starttls.");
            false
        }
    };
    let user_name = request.user_name.unwrap_or_default().trim().to_owned();
    if !is_name(&user_name, LONGEST_NAME) {
        errors.add("userName", "The user name of the account, often its mail address.");
    }

    let password = password_in(request.password, &mut errors);
    errors.check()?;
    let host = host.unwrap_or_default();
    let default_port = if starts_unencrypted { IMAP_PORT } else { IMAPS_PORT };
    let name = if user_name.contains('@') { user_name.clone() } else { format!("{user_name}@{host}") };
    let server = ServerAddress { host, port: request.port.unwrap_or(default_port), starts_unencrypted, user_name };
    let account = MailAccount::Password { server: server.clone(), password };
    check_account(api, open.person.user_id, &account).await?;
    let progress = ImportProgress { server: Some(server), ..ImportProgress::default() };
    let import = NewImport { source: MailImportSource::Imap, name, account: Some(account), progress };
    add(api, open.mailbox.id, open.person.user_id, import).await
}

fn password_in(password: Option<String>, errors: &mut FieldErrors) -> String {
    let password = password.unwrap_or_default();
    if password.is_empty() || password.chars().count() > LONGEST_PASSWORD || password.chars().any(char::is_control) {
        errors.add("password", "The password of the account. Gmail and others want an app password here.");
    }

    password
}

async fn check_account(api: &Api, user_id: Uuid, account: &MailAccount) -> Result<(), ApiError> {
    let key = format!("import:{}", ids::compact(user_id));
    let check = api.throttle.check(&[&key]).await;
    if let Some(retry_after) = check.retry_after {
        return Err(ApiError::rate_limited("Too many refused sign-ins. Try again later.", retry_after));
    }

    let Err(halt) = api.imports.connector().check(account).await else {
        api.throttle.record_success(&check, &[&key]).await;
        return Ok(());
    };
    let Halt::Problem { problem, .. } = &halt else {
        return Err(ApiError::not_ready("The server is not accepting mail: its storage is being switched."));
    };
    if *problem == ImportProblem::SignInRefused || *problem == ImportProblem::AddressRefused {
        api.throttle.record_failure(&[&key]).await;
    }

    let message = format!("a mail account cannot be imported: {}", problem.name());
    api.log.write(LogLevel::Information, LOG_SOURCE, &message, halt.cause());
    Err(ApiError::conflict(problem.detail()).reason(problem.name()))
}

pub struct NewImport {
    pub source: MailImportSource,
    pub name: String,
    pub account: Option<MailAccount>,
    pub progress: ImportProgress,
}

pub async fn add(api: &Api, mailbox_id: Uuid, user_id: Uuid, import: NewImport) -> Result<MailImport, ApiError> {
    let NewImport { source, name, account, progress } = import;
    check_room(api, mailbox_id).await?;
    let now = api.clock.now();
    let is_file = source == MailImportSource::File;
    let record = progress.to_record();
    let import = MailImport {
        id: ids::new_id_at(now),
        mailbox_id,
        user_id,
        source,
        state: if is_file { MailImportState::Running } else { MailImportState::Pending },
        source_name: name,
        connection_protected: account.map(|account| api.imports.protect(&account)).transpose()?,
        progress_json: record.progress_json,
        total_messages: 0,
        copied_messages: 0,
        skipped_messages: 0,
        last_error: None,
        created_at: now,
        finished_at: None,
    };
    api.storage.config.add_mail_import(&import, is_file.then(|| now + PART_KEPT_OPEN)).await?;
    Ok(import)
}

async fn check_room(api: &Api, mailbox_id: Uuid) -> Result<(), ApiError> {
    let imports = api.storage.config.mail_imports(mailbox_id).await?;
    let unfinished = imports.iter().filter(|import| !import.state.is_finished()).count();
    if unfinished < MOST_UNFINISHED {
        return Ok(());
    }

    let detail = format!("{MOST_UNFINISHED} imports of this mailbox are not finished. Wait, or cancel one.");
    Err(ApiError::conflict(detail).reason("too_many_imports"))
}

pub async fn pause(call: Call) -> Answer {
    let open = mailbox_to_fill(&call).await?;
    let import = asked_import(&call, &open.mailbox).await?;
    let close_after = call.api.clock.now() + PAUSED_FOR_AT_MOST;
    let is_paused = call.api.storage.config.pause_mail_import(import.id, close_after).await?;
    changed(&call, &open.mailbox, is_paused).await
}

pub async fn resume(call: Call) -> Answer {
    let open = mailbox_to_fill(&call).await?;
    let import = asked_import(&call, &open.mailbox).await?;
    let is_resumed = call.api.storage.config.resume_mail_import(import.id).await?;
    changed(&call, &open.mailbox, is_resumed).await
}

pub async fn cancel(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let import = asked_import(&call, &open.mailbox).await?;
    let (config, now) = (&call.api.storage.config, call.api.clock.now());
    let is_cancelled = config.finish_mail_import(import.id, MailImportState::Cancelled, None, now).await?;
    changed(&call, &open.mailbox, is_cancelled).await
}

pub async fn run_again(call: Call) -> Answer {
    let open = mailbox_to_fill(&call).await?;
    let request = call.read::<RunAgainRequest>().await?;
    let import = asked_import(&call, &open.mailbox).await?;
    let progress = ImportProgress::parse(&import.progress_json);
    let server = match (import.source, &progress.server) {
        (MailImportSource::Imap, Some(server)) => server.clone(),
        (MailImportSource::Microsoft, _) => {
            let detail = "Sign in to Microsoft again to run this import again.";
            return Err(ApiError::conflict(detail).reason("microsoft_sign_in_needed"));
        }
        _ => return Err(ApiError::conflict("Files are imported again as a new import.").reason("not_repeatable")),
    };
    if !import.state.is_finished() {
        return Err(not_possible_now());
    }

    let mut errors = FieldErrors::default();
    let password = password_in(request.password, &mut errors);
    errors.check()?;
    let account = MailAccount::Password { server, password };
    check_account(&call.api, open.person.user_id, &account).await?;
    let is_restarted = restart(&call.api, &import, &account).await?;
    changed(&call, &open.mailbox, is_restarted).await
}

pub async fn restart(api: &Api, import: &MailImport, account: &MailAccount) -> Result<bool, ApiError> {
    check_room(api, import.mailbox_id).await?;
    let mut progress = ImportProgress::parse(&import.progress_json);
    progress.starts_again();
    let connection = api.imports.protect(account)?;
    Ok(api.storage.config.restart_mail_import(import.id, Some(&connection), &progress.to_json()).await?)
}

pub async fn add_part(call: Call) -> Answer {
    let open = mailbox_to_fill(&call).await?;
    let import = asked_import(&call, &open.mailbox).await?;
    if import.source != MailImportSource::File || import.state != MailImportState::Running {
        return Err(not_possible_now());
    }

    let mut query = call.query();
    let file = query.text("file", LONGEST_FILE_NAME);
    let folder = query.text("folder", LONGEST_FOLDER_NAME);
    let size = query.number("size", 0, 1, LARGEST_FILE);
    let offset = query.number("offset", 0, 0, LARGEST_FILE);
    if query.value("file").is_none() {
        query.refuse("file", "Name the file.");
    }

    if query.value("size").is_none() {
        query.refuse("size", "The size of the whole file in bytes.");
    }

    query.check()?;
    let _reservation = reserve(&call)?;
    let largest = usize::try_from(call.api.imports.part_bytes()).unwrap_or(usize::MAX);
    let content = timeout(TIME_TO_RECEIVE_A_PART, call.read_bytes(largest)).await;
    let content = content.map_err(|_| ApiError::invalid("$", "The part did not arrive in time."))??;
    let part =
        FilePart { file: file.unwrap_or_default(), folder, size: size as u64, offset: offset as u64, content };
    match call.api.imports.add_part(&open.mailbox, &import, part).await {
        Ok(_) => answers::ok(&ImportAnswer::of(&asked_import(&call, &open.mailbox).await?)),
        Err(PartError::Failed(error)) => Err(error.into()),
        Err(PartError::Refused(refusal)) => Err(refused(refusal)),
    }
}

fn refused(refusal: PartRefusal) -> ApiError {
    match refusal {
        PartRefusal::WrongOffset { next_offset } => {
            let detail = "The file continues at another place.";
            ApiError::conflict(detail).reason("wrong_offset").with("nextOffset", next_offset)
        }
        PartRefusal::WrongLength { expected } => {
            ApiError::invalid("$", format!("The part of the file at this offset must have {expected} bytes."))
        }
        PartRefusal::NoMail => {
            let detail = "The file holds no mail. Files of the kinds mbox and eml can be imported.";
            ApiError::conflict(detail).reason("no_mail_in_file")
        }
        PartRefusal::MailboxFull => full(),
        PartRefusal::ChangedMeanwhile => {
            let detail = "The import changed while this part arrived. Read it, and go on from there.";
            ApiError::conflict(detail).reason("import_changed")
        }
    }
}

pub async fn finish(call: Call) -> Answer {
    let open = mailbox_to_fill(&call).await?;
    let import = asked_import(&call, &open.mailbox).await?;
    if import.source != MailImportSource::File || import.state != MailImportState::Running {
        return Err(not_possible_now());
    }

    let upload = ImportProgress::parse(&import.progress_json).upload;
    if let Some(upload) = upload.filter(|upload| !upload.is_complete()) {
        let detail = "The last file has not arrived completely. Send the rest, or cancel the import.";
        let error = ApiError::conflict(detail).reason("upload_unfinished");
        return Err(error.with("nextOffset", upload.next_offset));
    }

    call.api.imports.finish(&import, None).await?;
    answers::ok(&ImportAnswer::of(&asked_import(&call, &open.mailbox).await?))
}

async fn mailbox_to_fill(call: &Call) -> Result<OpenMailbox, ApiError> {
    let open = call.mailbox(MailboxPermission::Send).await?;
    check_enabled(&call.api)?;
    Ok(open)
}

pub fn check_enabled(api: &Api) -> Result<&Imports, ApiError> {
    if api.settings().import.enabled {
        return Ok(&api.imports);
    }

    Err(ApiError::conflict("Importing mail is switched off on this server.").reason("import_disabled"))
}

pub fn not_possible_now() -> ApiError {
    ApiError::conflict("This is not possible in the state the import is in.").reason("import_state")
}

pub async fn import_named(api: &Api, mailbox: &Mailbox, id: Option<Uuid>) -> Result<MailImport, ApiError> {
    let import = match id {
        Some(id) => api.storage.config.mail_import(mailbox.id, id).await?,
        None => None,
    };
    import.ok_or_else(|| ApiError::not_found("Import not found."))
}

async fn asked_import(call: &Call, mailbox: &Mailbox) -> Result<MailImport, ApiError> {
    import_named(&call.api, mailbox, call.path_id("importId")).await
}

async fn changed(call: &Call, mailbox: &Mailbox, is_changed: bool) -> Answer {
    if !is_changed {
        return Err(not_possible_now());
    }

    answers::ok(&ImportAnswer::of(&asked_import(call, mailbox).await?))
}
