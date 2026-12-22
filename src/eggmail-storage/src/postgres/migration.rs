use std::fmt::Write as _;

use super::connection_string::ConnectionString;
use super::pools::PostgresPools;
use super::{advisory_locks, errors};
use crate::engine::{Row, Session};
use crate::error::{Result, StorageError};
use crate::schema;

const SCRIPT_TAG: &str = "$eggmail_migrate$";

pub const READ_ONLY_TABLES: [&str; 7] = [
    "message_index",
    "message_recipient",
    "message_event",
    "message_content",
    "message_raw_retained",
    "stat_aggregate",
    "recent_event",
];

pub fn script(runtime_role: Option<&str>, read_only_role: Option<&str>) -> Result<String> {
    if [runtime_role, read_only_role].into_iter().flatten().any(|role| role.contains(SCRIPT_TAG)) {
        return Err(StorageError::invalid_input("A role name must not contain the script's dollar-quote tag."));
    }

    let mut script = format!(
        "-- EggMail schema migration. Idempotent: safe to run repeatedly and from several nodes at once.\n\
         -- Run as the schema owner role.\n\
         DO {SCRIPT_TAG}\nBEGIN\n  PERFORM pg_advisory_xact_lock({});\n  \
         CREATE TABLE IF NOT EXISTS eggmail_schema_version (version integer PRIMARY KEY, description text NOT NULL, \
         applied_at timestamptz NOT NULL DEFAULT now());\n",
        advisory_locks::MIGRATE
    );
    for (version, description, sql) in schema::POSTGRES_STEPS {
        let _ = write!(
            script,
            "  IF NOT EXISTS (SELECT 1 FROM eggmail_schema_version WHERE version = {version}) THEN\n{sql}\n    \
             INSERT INTO eggmail_schema_version (version, description) VALUES ({version}, '{description}');\n  \
             END IF;\n"
        );
    }

    if let Some(role) = runtime_role {
        script.push_str(&runtime_grants(role));
    }

    if let Some(role) = read_only_role {
        let role = quote_identifier(role);
        let tables = READ_ONLY_TABLES.join(", ");
        let _ = write!(
            script,
            "  GRANT USAGE ON SCHEMA public TO {role};\n  GRANT SELECT ON {tables} TO {role};\n"
        );
    }

    let _ = write!(script, "END\n{SCRIPT_TAG};\n");
    Ok(script)
}

pub fn role_of(connection_string: &str) -> Result<Option<String>> {
    Ok(ConnectionString::parse(connection_string)?.user().map(str::to_owned))
}

fn runtime_grants(role: &str) -> String {
    let role = quote_identifier(role);
    let role_in_format = role.replace('%', "%%").replace('\'', "''");
    format!(
        "  GRANT USAGE ON SCHEMA public TO {role};\n  \
         GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO {role};\n  \
         GRANT USAGE, SELECT, UPDATE ON ALL SEQUENCES IN SCHEMA public TO {role};\n  \
         EXECUTE format('ALTER DEFAULT PRIVILEGES FOR ROLE %I IN SCHEMA public GRANT SELECT, INSERT, UPDATE, DELETE \
         ON TABLES TO {role_in_format}', current_user);\n  \
         EXECUTE format('ALTER DEFAULT PRIVILEGES FOR ROLE %I IN SCHEMA public GRANT USAGE, SELECT, UPDATE \
         ON SEQUENCES TO {role_in_format}', current_user);\n"
    )
}

fn quote_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

impl PostgresPools {
    pub(crate) async fn migrate(&self) -> Result<()> {
        let read_only_role = self.roles.read_only_to_grant();
        let script = script(self.roles.runtime_to_grant(), read_only_role)?;
        let applied = self.as_owner().await?.run_script(&script).await;
        match (applied, read_only_role) {
            (Err(error), Some(role)) if errors::sql_state(&error) == Some(errors::UNDEFINED_OBJECT) => {
                Err(StorageError::failed(format!(
                    "The migration could not grant the read-only role '{role}' (Postgres:ReadOnlyConnectionString): it \
                     does not exist ({error}). Create it first, as a login role (CREATE ROLE {role} LOGIN PASSWORD \
                     '...'), or remove Postgres:ReadOnlyConnectionString."
                ))
                .caused_by(error))
            }
            (applied, _) => applied,
        }
    }

    pub(crate) async fn require_current_schema(&self) -> Result<()> {
        let version = schema_version(&mut self.as_runtime().await?).await?;
        if version == schema::VERSION {
            return Ok(());
        }

        Err(StorageError::failed(format!(
            "The database schema is at version {version} but this build needs version {}. Enable Postgres:AutoMigrate \
             or apply the script of 'mta migrate-db --script' as the owner role.",
            schema::VERSION
        )))
    }

    pub(crate) async fn require_readable_history(&self) -> Result<()> {
        let role = self.roles.read_only.as_deref().unwrap_or_default();
        let checked = match self.as_reader().await {
            Ok(None) => return Ok(()),
            Ok(Some(mut session)) => session.query("SELECT 1 FROM message_index LIMIT 1", &[]).await.map(drop),
            Err(error) => Err(error),
        };
        checked.map_err(|error| {
            let message = if errors::sql_state(&error) == Some(errors::INSUFFICIENT_PRIVILEGE) {
                format!(
                    "The read-only role '{role}' (Postgres:ReadOnlyConnectionString) cannot read the history tables. \
                     Apply the migration with the read-only role named (Postgres:AutoMigrate, or mta migrate-db with \
                     the same configuration)."
                )
            } else {
                format!(
                    "The read-only connection (Postgres:ReadOnlyConnectionString, role '{role}') cannot be used: \
                     {error}"
                )
            };
            StorageError::failed(message).caused_by(error)
        })
    }
}

pub(crate) async fn schema_version(session: &mut Session) -> Result<i64> {
    let exists = session
        .record("SELECT to_regclass('public.eggmail_schema_version') IS NOT NULL", &[], Row::flag)
        .await?;
    if exists != Some(true) {
        return Ok(0);
    }

    let version = session.record("SELECT max(version) FROM eggmail_schema_version", &[], Row::opt_int).await?;
    Ok(version.flatten().unwrap_or(0))
}
