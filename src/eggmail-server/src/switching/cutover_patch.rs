use std::fmt;

use serde_json::Value;
use uuid::Uuid;

use super::pointer::{INLINE_KEY, OWNER_CONNECTION_KEY, PointerSetting, READ_ONLY_CONNECTION_KEY};
use crate::settings::layers::SettingLayers;

const CONFIG_MAP: &str = "eggmail-config";
const DATABASE_SECRET: &str = "eggmail-postgres";
const KEY_RING_SECRET: &str = "eggmail-key-ring";

pub(super) struct CutoverPatch<'p> {
    pub(super) switch_id: Uuid,
    pub(super) pointer: &'p [PointerSetting],
    pub(super) carried: &'p [PointerSetting],
    pub(super) suppliers: &'p [(&'p str, &'p str)],
    pub(super) current: &'p SettingLayers,
}

impl CutoverPatch<'_> {
    fn settings(&self) -> impl Iterator<Item = &PointerSetting> {
        self.pointer.iter().chain(self.carried)
    }

    fn note_on(&self, setting: &PointerSetting) -> String {
        let current = if setting.is_secret {
            "<secret, not shown>"
        } else {
            self.current.value(&setting.key).unwrap_or("<not set>")
        };
        let supplier = self.suppliers.iter().find(|(key, _)| *key == setting.key);
        let set_by = supplier.map(|(_, supplier)| format!("set by {supplier}; ")).unwrap_or_default();
        format!("  ({set_by}was: {current})")
    }
}

impl fmt::Display for CutoverPatch<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "# Cutover patch for backend switch {}", self.switch_id)?;
        writeln!(f, "# Secrets are referenced by name and never printed.")?;
        writeln!(f, "\n## Environment variables (change or add)")?;
        for setting in self.settings() {
            let (name, note) = (variable_of(setting), self.note_on(setting));
            if setting.is_secret {
                writeln!(f, "{name}=<value of secret {}>{note}", SecretPlace::of(setting))?;
            } else {
                writeln!(f, "{name}={}{note}", setting.value)?;
            }
        }

        writeln!(f, "\n## Kubernetes ConfigMap patch (kubectl patch configmap {CONFIG_MAP} --type merge -p ...)")?;
        writeln!(f, "# A variable that the pod sets under env: wins over the ConfigMap; change it there instead.")?;
        writeln!(f, "data:")?;
        for setting in self.settings().filter(|setting| !setting.is_secret) {
            writeln!(f, "  {}: {}", variable_of(setting), quoted(&setting.value))?;
        }

        for setting in self.settings().filter(|setting| setting.is_secret) {
            let (place, name) = (SecretPlace::of(setting), variable_of(setting));
            writeln!(
                f,
                "# secret: create or update key '{}' in Secret '{}' and reference it as environment variable {name} \
                 (valueFrom.secretKeyRef)",
                place.key, place.secret
            )?;
        }

        writeln!(f, "\n## Docker Compose override (docker-compose.override.yml)")?;
        writeln!(f, "services:\n  eggmail:\n    environment:")?;
        for setting in self.settings() {
            let name = variable_of(setting);
            if setting.is_secret {
                writeln!(f, "      {name}: ${{EGGMAIL_{}}}", name.replace("__", "_").to_uppercase())?;
            } else {
                writeln!(f, "      {name}: {}", quoted(&setting.value).replace('$', "$$"))?;
            }
        }

        writeln!(
            f,
            "\nAfter the restart the target is confirmed Active by the startup gate and starts accepting and \
             dispatching."
        )
    }
}

fn variable_of(setting: &PointerSetting) -> String {
    setting.key.replace(':', "__")
}

struct SecretPlace {
    secret: &'static str,
    key: &'static str,
}

impl SecretPlace {
    fn of(setting: &PointerSetting) -> Self {
        let (secret, key) = if setting.key.eq_ignore_ascii_case(INLINE_KEY) {
            (KEY_RING_SECRET, "key")
        } else if setting.key == OWNER_CONNECTION_KEY {
            (DATABASE_SECRET, "owner-connection-string")
        } else if setting.key == READ_ONLY_CONNECTION_KEY {
            (DATABASE_SECRET, "read-only-connection-string")
        } else {
            (DATABASE_SECRET, "runtime-connection-string")
        };
        Self { secret, key }
    }
}

impl fmt::Display for SecretPlace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.secret, self.key)
    }
}

fn quoted(value: &str) -> String {
    Value::from(value).to_string()
}
