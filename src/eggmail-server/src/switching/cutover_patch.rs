use std::fmt;

use serde_json::Value;
use uuid::Uuid;

use super::pointer::PointerSetting;
use crate::settings::layers::SettingLayers;

const SECRET_NAME: &str = "eggmail-storage";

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
                writeln!(f, "{name}=<value of secret {SECRET_NAME}/{}>{note}", secret_key_of(setting))?;
            } else {
                writeln!(f, "{name}={}{note}", setting.value)?;
            }
        }

        writeln!(f, "\n## Kubernetes ConfigMap patch (kubectl patch configmap eggmail --type merge -p ...)")?;
        writeln!(f, "data:")?;
        for setting in self.settings().filter(|setting| !setting.is_secret) {
            writeln!(f, "  {}: {}", variable_of(setting), quoted(&setting.value))?;
        }

        for setting in self.settings().filter(|setting| setting.is_secret) {
            writeln!(
                f,
                "# secret: create or update key '{}' in Secret '{SECRET_NAME}' and reference it as environment \
                 variable {} (valueFrom.secretKeyRef)",
                secret_key_of(setting),
                variable_of(setting)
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

fn secret_key_of(setting: &PointerSetting) -> String {
    setting.key.rsplit(':').next().unwrap_or_default().to_lowercase()
}

fn quoted(value: &str) -> String {
    Value::from(value).to_string()
}
