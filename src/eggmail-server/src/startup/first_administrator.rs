use std::io::{self, Write};

use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_storage::stores::config::ConfigStore;
use zeroize::Zeroizing;

use super::LOG_SOURCE;
use crate::error::{Result, ServerError};
use crate::security::dashboard_accounts::{NewAccount, generate_password, has_administrator, password_problem};
use crate::settings::dashboard::FirstAdministratorSettings;

pub const NOTICE_START: &str =
    "==================== EGGMAIL FIRST START: DASHBOARD ADMINISTRATOR ====================";
pub const NOTICE_END: &str =
    "==================== END OF THE ONE-TIME PASSWORD (it is never shown again) ====================";
pub const RECOVERY_COMMAND: &str = "docker stop eggmail && docker run --rm -v eggmail-data:/data -e \
                                    MTA_ADMIN_PASSWORD='<a new password>' ghcr.io/eggspot/eggmail:nightly admin create \
                                    --user rescue && docker start eggmail";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirstAdministrator {
    AlreadyExists,
    Created,
    CreatedWithPassword(String),
}

pub async fn ensure(
    settings: &FirstAdministratorSettings,
    config: &ConfigStore,
    clock: &dyn Clock,
    log: &dyn MtaLog,
) -> Result<FirstAdministrator> {
    if has_administrator(config).await? {
        return Ok(FirstAdministrator::AlreadyExists);
    }

    let chosen = chosen_password(settings)?;
    let password = chosen.clone().unwrap_or_else(|| Zeroizing::new(generate_password()));
    let name = settings.user_name.trim();
    let account =
        NewAccount { must_change_password: chosen.is_none(), ..NewAccount::administrator(name, &password) };
    if let Some(problem) = account.problem() {
        return Err(ServerError::new(format!("EGGMAIL_ADMIN_USER / EGGMAIL_ADMIN_PASSWORD: {problem}")));
    }

    match account.create(config, clock).await {
        Err(error) if error.is_conflict() && has_administrator(config).await? => {
            return Ok(FirstAdministrator::AlreadyExists);
        }
        Err(error) if error.is_conflict() => {
            return Err(ServerError::new(format!(
                "The user name '{name}' is already used by an account that is not an administrator. Choose another with \
                 EGGMAIL_ADMIN_USER."
            )));
        }
        created => created?,
    };
    if chosen.is_some() {
        let message = format!("Created the first dashboard administrator '{name}'.");
        log.write(LogLevel::Information, LOG_SOURCE, &message, None);
        return Ok(FirstAdministrator::Created);
    }

    let message = format!(
        "Created the first dashboard administrator '{name}' with a GENERATED password, shown once in the delimited block \
         of the console log. Sign in and choose a new password: the dashboard asks for it first."
    );
    log.write(LogLevel::Warning, LOG_SOURCE, &message, None);
    Ok(FirstAdministrator::CreatedWithPassword(password.to_string()))
}

fn chosen_password(settings: &FirstAdministratorSettings) -> Result<Option<Zeroizing<String>>> {
    let trimmed = |text: &str| Zeroizing::new(text.trim().to_owned());
    match (&settings.password, &settings.password_file) {
        (None, None) => Ok(None),
        (Some(_), Some(_)) => Err(ServerError::new(
            "EGGMAIL_ADMIN_PASSWORD and EGGMAIL_ADMIN_PASSWORD_FILE are both set (Dashboard:BootstrapAdminPassword and \
             Dashboard:BootstrapAdminPasswordFile). Set only one: the file form keeps the password out of the \
             environment.",
        )),
        (Some(password), None) => match password_problem(password.trim()) {
            None => Ok(Some(trimmed(password))),
            Some(weakness) => Err(ServerError::new(format!(
                "EGGMAIL_ADMIN_PASSWORD is not acceptable: {weakness} Choose a longer one, or leave it unset and the \
                 server generates a password and prints it once."
            ))),
        },
        (None, Some(file)) => {
            let shown = file.display();
            let content = std::fs::read_to_string(file).map(Zeroizing::new).map_err(|error| {
                ServerError::new(format!(
                    "The administrator password file '{shown}' cannot be read ({error}). Create it (the application \
                     user must be able to read it), or leave EGGMAIL_ADMIN_PASSWORD_FILE unset and the server generates \
                     a password and prints it once."
                ))
            })?;
            match password_problem(content.trim()) {
                None => Ok(Some(trimmed(&content))),
                Some(weakness) => Err(ServerError::new(format!(
                    "The administrator password in '{shown}' is not acceptable: {weakness} Put a longer one in the \
                     file, or leave EGGMAIL_ADMIN_PASSWORD_FILE unset and the server generates a password and prints it \
                     once."
                ))),
            }
        }
    }
}

pub fn write_notice(output: &mut dyn Write, user_name: &str, password: &str, https_port: u16) -> io::Result<()> {
    write!(
        output,
        "
{NOTICE_START}
  user name: {user_name}
  password:  {password}

  This password is shown ONLY THIS ONCE and is stored only as a hash: copy it now. It is a temporary one: the dashboard
  asks you to choose your own at the first sign-in. Until then anyone who can read this log (docker log files, a log
  shipper) can sign in; change it at once.
  Sign in at https://<this server>:{https_port} (with the Docker quick start that is https://localhost:8443; the
  certificate is self-signed until you set up a real one).
  To choose the password yourself, set EGGMAIL_ADMIN_PASSWORD_FILE (or EGGMAIL_ADMIN_PASSWORD) before the first start:
  then nothing is printed.
  If you lose it, create another administrator (with SQLite the server container must be stopped, the image name and
  volume are yours to adapt):
    {RECOVERY_COMMAND}
{NOTICE_END}

"
    )?;
    output.flush()
}
