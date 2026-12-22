use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use eggmail_storage::StorageBackend;
use eggmail_storage_portability::SwitchMode;

use crate::switching::target::backend_of_name;

const DEFAULT_PASSPHRASE_VARIABLE: &str = "EGGMAIL_BUNDLE_PASSPHRASE";

pub(super) const USAGE: &str = "\
Usage: mta migrate-storage <subcommand> [options]
Subcommands (in the order of a switch):
  preflight   check the source and the target; nothing is changed
  export      stop accepting (--drain, the default, or --quiesce), fence the source and write the bundle
  import      import the bundle into the empty target
  verify      re-check the bundle and the target against the manifest
  confirm     confirm the verified target
  activate    write the new storage pointer to the bootstrap file, or print the cutover patch
  rollback    before activation: discard the target, clear the fence and marks, resume the source
  finalize    after the target is active: mark the source finalized (the old data is never deleted)
  status      where the switch stands
Options:
  --to postgres|sqlite          the target backend (the target settings go under SwitchTarget:, for example
                                --SwitchTarget:Sqlite:DataDirectory=/data2 or --target-dir /data2)
  --target-dir <dir>            the data directory of an SQLite target
  --bundle <dir>                the bundle directory
  --drain | --quiesce           how to hand over queued mail (default --drain)
  --quiesce-timeout <seconds>   how long in-flight deliveries may finish (default Switch:QuiesceTimeoutSeconds, 30)
  --wait <seconds>              with --drain: wait this long for the queue to empty
  --skip-history                leave per-message history out (export) or do not import it (import)
  --history-only                import only history (the backfill after activation)
  --history-after-activation    record that history is copied after activation
  --dry-run                     run the checks and stop
  --passphrase-file <file>      the export passphrase, from a file
  --passphrase-env <NAME>       ... or from this environment variable (default EGGMAIL_BUNDLE_PASSPHRASE)
  --accept-unprotected-keys     acknowledge a target with Secrets:KeyProtection=None
  --source-only                 rollback: clear only the source
  --delete-bundle               finalize: delete the bundle directory
  --bootstrap-file <file>       the bootstrap file to write (default: <data directory>/bootstrap.json)
  --Key=value                   any configuration key
The passphrase is never accepted on the command line. SQLite data directories must not be in use: stop the server \
first.";

const PASSPHRASE_ON_COMMAND_LINE: &str = "The passphrase is never accepted on the command line (it would end up in \
                                          the process list and shell history). Use --passphrase-file or \
                                          --passphrase-env.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Preflight,
    Export,
    Import,
    Verify,
    Confirm,
    Activate,
    Rollback,
    Finalize,
    Status,
}

impl Step {
    const ALL: [Self; 9] = [
        Self::Preflight,
        Self::Export,
        Self::Import,
        Self::Verify,
        Self::Confirm,
        Self::Activate,
        Self::Rollback,
        Self::Finalize,
        Self::Status,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Preflight => "preflight",
            Self::Export => "export",
            Self::Import => "import",
            Self::Verify => "verify",
            Self::Confirm => "confirm",
            Self::Activate => "activate",
            Self::Rollback => "rollback",
            Self::Finalize => "finalize",
            Self::Status => "status",
        }
    }

    fn named(name: &str) -> Result<Self, String> {
        let step = Self::ALL.into_iter().find(|step| step.name().eq_ignore_ascii_case(name));
        step.ok_or_else(|| format!("Unknown subcommand '{name}'."))
    }

    pub(super) fn concerns_only_the_target(self) -> bool {
        matches!(self, Self::Import | Self::Verify | Self::Confirm)
    }

    pub(super) fn concerns_the_source_after_activation(self) -> bool {
        matches!(self, Self::Activate | Self::Rollback | Self::Finalize | Self::Status)
    }
}

pub(super) enum Request {
    Help,
    Run(Box<Arguments>),
}

pub(super) struct Arguments {
    pub(super) step: Step,
    pub(super) to: Option<StorageBackend>,
    pub(super) target_directory: Option<String>,
    pub(super) bundle: Option<PathBuf>,
    pub(super) mode: SwitchMode,
    pub(super) quiesce_timeout: Option<Duration>,
    pub(super) wait: Duration,
    pub(super) skips_history: bool,
    pub(super) is_history_only: bool,
    pub(super) copies_history_after_activation: bool,
    pub(super) is_dry_run: bool,
    pub(super) accepts_unprotected_keys: bool,
    pub(super) is_source_only: bool,
    pub(super) deletes_bundle: bool,
    pub(super) bootstrap_file: Option<PathBuf>,
    pub(super) settings: Vec<String>,
    passphrase_file: Option<PathBuf>,
    passphrase_variable: Option<String>,
}

const OPTIONS_WITH_VALUES: [&str; 8] = [
    "to",
    "target-dir",
    "bundle",
    "quiesce-timeout",
    "wait",
    "passphrase-file",
    "passphrase-env",
    "bootstrap-file",
];

const FLAGS: [&str; 9] = [
    "drain",
    "quiesce",
    "skip-history",
    "history-only",
    "history-after-activation",
    "dry-run",
    "accept-unprotected-keys",
    "source-only",
    "delete-bundle",
];

#[derive(Default)]
struct Words {
    subcommand: Option<String>,
    values: BTreeMap<&'static str, String>,
    flags: Vec<&'static str>,
    settings: Vec<String>,
    asks_for_help: bool,
}

impl Words {
    fn split(arguments: Vec<String>) -> Result<Self, String> {
        let mut words = Self::default();
        let mut arguments = arguments.into_iter().peekable();
        while let Some(argument) = arguments.next() {
            let Some(option) = argument.strip_prefix("--") else {
                if words.subcommand.is_some() {
                    return Err(format!("Unexpected argument '{argument}'."));
                }

                words.subcommand = Some(argument);
                continue;
            };
            let (name, value) = match option.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (option, None),
            };
            let known = |names: &[&'static str]| names.iter().copied().find(|known| known.eq_ignore_ascii_case(name));
            if name.eq_ignore_ascii_case("passphrase") {
                return Err(PASSPHRASE_ON_COMMAND_LINE.to_owned());
            }

            if let Some(name) = known(&OPTIONS_WITH_VALUES) {
                let value = value.or_else(|| arguments.next_if(|next| !next.starts_with("--")));
                words.values.insert(name, value.ok_or_else(|| format!("--{name} needs a value."))?);
            } else if value.is_some() {
                words.settings.push(argument);
            } else if let Some(name) = known(&FLAGS) {
                words.flags.push(name);
            } else if name.eq_ignore_ascii_case("help") {
                words.asks_for_help = true;
            } else {
                return Err(format!("Unknown option '{argument}'."));
            }
        }

        Ok(words)
    }

    fn has(&self, flag: &str) -> bool {
        self.flags.contains(&flag)
    }

    fn seconds(&self, option: &'static str) -> Result<Option<Duration>, String> {
        let Some(text) = self.values.get(option) else {
            return Ok(None);
        };
        let seconds = text.parse::<u32>().map_err(|_| format!("--{option} must be a number of seconds, not '{text}'."));
        seconds.map(|seconds| Some(Duration::from_secs(seconds.into())))
    }
}

impl Request {
    pub(super) fn parse(arguments: Vec<String>) -> Result<Self, String> {
        let words = Words::split(arguments)?;
        if words.asks_for_help {
            return Ok(Self::Help);
        }

        Arguments::of(words).map(|arguments| Self::Run(Box::new(arguments)))
    }
}

impl Arguments {
    fn of(mut words: Words) -> Result<Self, String> {
        let step = words.subcommand.as_deref().ok_or("A subcommand is needed.").map_err(str::to_owned)?;
        let step = Step::named(step)?;
        if words.has("drain") && words.has("quiesce") {
            return Err("Choose --drain or --quiesce, not both.".to_owned());
        }

        let quiesce_timeout = words.seconds("quiesce-timeout")?;
        if quiesce_timeout.is_some_and(|timeout| timeout.is_zero()) {
            return Err("--quiesce-timeout must be at least 1 second.".to_owned());
        }

        let wait = words.seconds("wait")?.unwrap_or_default();
        let to = words.values.remove("to").map(|name| {
            backend_of_name(&name).ok_or_else(|| format!("--to must be 'postgres' or 'sqlite', not '{name}'."))
        });
        let arguments = Self {
            step,
            to: to.transpose()?,
            target_directory: words.values.remove("target-dir"),
            bundle: words.values.remove("bundle").map(PathBuf::from),
            mode: if words.has("quiesce") { SwitchMode::Quiesce } else { SwitchMode::Drain },
            quiesce_timeout,
            wait,
            skips_history: words.has("skip-history"),
            is_history_only: words.has("history-only"),
            copies_history_after_activation: words.has("history-after-activation"),
            is_dry_run: words.has("dry-run"),
            accepts_unprotected_keys: words.has("accept-unprotected-keys"),
            is_source_only: words.has("source-only"),
            deletes_bundle: words.has("delete-bundle"),
            bootstrap_file: words.values.remove("bootstrap-file").map(PathBuf::from),
            passphrase_file: words.values.remove("passphrase-file").map(PathBuf::from),
            passphrase_variable: words.values.remove("passphrase-env"),
            settings: words.settings,
        };
        arguments.require_what_the_step_needs()?;
        Ok(arguments)
    }

    fn require_what_the_step_needs(&self) -> Result<(), String> {
        let step = self.step;
        if matches!(step, Step::Export | Step::Import | Step::Verify) && self.bundle.is_none() {
            return Err("--bundle <directory> is required.".to_owned());
        }

        let needs_target = match step {
            Step::Activate | Step::Finalize => true,
            Step::Rollback => !self.is_source_only,
            _ => false,
        };
        if needs_target && self.to.is_none() {
            let name = step.name();
            return Err(format!("'{name}' needs --to (the target backend and its SwitchTarget:* settings)."));
        }

        Ok(())
    }

    pub(super) fn passphrase(&self, environment: &BTreeMap<String, String>) -> Result<String, String> {
        let is_needed = match self.step {
            Step::Export => !self.is_dry_run,
            step => matches!(step, Step::Import | Step::Verify),
        };
        if !is_needed {
            return Ok(String::new());
        }

        if let Some(file) = &self.passphrase_file {
            return passphrase_in(file);
        }

        let variable = self.passphrase_variable.as_deref().unwrap_or(DEFAULT_PASSPHRASE_VARIABLE);
        environment.get(variable).filter(|passphrase| !passphrase.is_empty()).cloned().ok_or_else(|| {
            format!(
                "The export passphrase is missing: put it in a file (--passphrase-file) or in the environment \
                 variable {variable} (--passphrase-env). It is never read from the command line."
            )
        })
    }
}

fn passphrase_in(file: &Path) -> Result<String, String> {
    let name = file.display();
    let text = std::fs::read_to_string(file).map_err(|error| match error.kind() {
        ErrorKind::NotFound => format!("The passphrase file '{name}' does not exist."),
        _ => format!("The passphrase file '{name}' cannot be read: {error}"),
    })?;
    let passphrase = text.trim_end_matches(['\r', '\n']);
    if passphrase.is_empty() {
        return Err(format!("The passphrase file '{name}' is empty."));
    }

    Ok(passphrase.to_owned())
}
