use std::path::PathBuf;

use zeroize::Zeroizing;

use super::reader::SettingsReader;

#[derive(Clone)]
pub struct SecretSource {
    key: &'static str,
    value: Option<String>,
    file: Option<PathBuf>,
}

impl SecretSource {
    pub(super) fn read(reader: &SettingsReader<'_>, key: &'static str) -> Self {
        Self { key, value: reader.optional(key), file: reader.optional(&format!("{key}File")) }
    }

    pub fn is_set(&self) -> bool {
        self.value.is_some() || self.file.is_some()
    }

    pub fn is_set_twice(&self) -> bool {
        self.value.is_some() && self.file.is_some()
    }

    pub fn load(&self) -> Result<Option<Zeroizing<String>>, String> {
        let secret = match (&self.value, &self.file) {
            (Some(secret), _) => Zeroizing::new(secret.clone()),
            (None, Some(file)) => Zeroizing::new(
                std::fs::read_to_string(file)
                    .map_err(|error| format!("{}File '{}' cannot be read: {error}", self.key, file.display()))?,
            ),
            (None, None) => return Ok(None),
        };
        Ok(Some(Zeroizing::new(secret.trim().to_owned())))
    }
}
