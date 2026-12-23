use std::path::PathBuf;

use eggmail_http_client::Url;
use eggmail_webhooks::{PlatformEndpoint, SigningSecret};
use zeroize::Zeroizing;

use super::problems::Problems;
use super::reader::SettingsReader;
use super::tls::web_url;

const SHORTEST_SECRET: usize = "whsec_".len() + 32;

#[derive(Clone)]
pub struct PlatformSettings {
    pub events_url: Option<String>,
    pub events_secret: Option<String>,
    pub events_secret_file: Option<PathBuf>,
}

impl PlatformSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            events_url: reader.optional("Platform:Events:Url"),
            events_secret: reader.optional("Platform:Events:Secret"),
            events_secret_file: reader.optional("Platform:Events:SecretFile"),
        }
    }

    pub fn events_endpoint(&self) -> Result<Option<PlatformEndpoint>, String> {
        let Some(url) = self.usable_url() else {
            return Ok(None);
        };
        let secret = Zeroizing::new(match (&self.events_secret, &self.events_secret_file) {
            (Some(secret), _) => secret.clone(),
            (None, Some(file)) => std::fs::read_to_string(file).map_err(|error| {
                format!("Platform:Events:SecretFile '{}' cannot be read: {error}", file.display())
            })?,
            (None, None) => String::new(),
        });
        let secret = secret.trim();
        let is_long_enough = secret.starts_with("whsec_") && secret.len() >= SHORTEST_SECRET;
        match SigningSecret::parse(secret) {
            Ok(secret) if is_long_enough => Ok(Some(PlatformEndpoint { url: url.into(), secret })),
            _ => Err("The secret of Platform:Events must be whsec_ followed by at least 24 random bytes in base64."
                .to_owned()),
        }
    }

    pub(super) fn check(&self, problems: &mut Problems) {
        let secrets = usize::from(self.events_secret.is_some()) + usize::from(self.events_secret_file.is_some());
        if self.events_url.is_none() {
            problems.add_unless(secrets == 0, "Platform:Events:Url is required when a secret of it is set.");
            return;
        }

        problems.add_unless(
            self.usable_url().is_some(),
            "Platform:Events:Url must be an http or https address without credentials or fragment.",
        );
        problems.add_unless(secrets == 1, "Set either Platform:Events:Secret or Platform:Events:SecretFile.");
    }

    fn usable_url(&self) -> Option<Url> {
        let url = web_url(self.events_url.as_deref()?)?;
        (url.username().is_empty() && url.password().is_none() && url.fragment().is_none()).then_some(url)
    }
}
