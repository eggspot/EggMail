use std::time::Duration;

use eggmail_http_client::Url;

use super::problems::Problems;
use super::reader::SettingsReader;
use super::secret_source::SecretSource;
use super::tls::web_url;
use crate::spam_filter::below;

const CHECK_PATH: &str = "checkv2";
const LONGEST_TIMEOUT: Duration = Duration::from_mins(1);

#[derive(Clone)]
pub struct SpamFilterSettings {
    pub url: Option<String>,
    pub learn_url: Option<String>,
    pub password: SecretSource,
    pub timeout: Duration,
}

impl SpamFilterSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            url: reader.optional("SpamFilter:Rspamd:Url"),
            learn_url: reader.optional("SpamFilter:Rspamd:LearnUrl"),
            password: SecretSource::read(reader, "SpamFilter:Rspamd:Password"),
            timeout: reader.value("SpamFilter:Rspamd:Timeout", Duration::from_secs(5)),
        }
    }

    pub fn check_url(&self) -> Option<Url> {
        usable_url(self.url.as_deref()).map(|url| below(&url, CHECK_PATH))
    }

    pub fn learn_url(&self) -> Option<Url> {
        usable_url(self.learn_url.as_deref())
    }

    pub(super) fn check(&self, problems: &mut Problems) {
        if self.url.is_none() {
            problems.add_unless(
                self.learn_url.is_none() && !self.password.is_set(),
                "SpamFilter:Rspamd:Url is required when another setting of SpamFilter:Rspamd is set.",
            );
            return;
        }

        problems.add_unless(
            self.check_url().is_some(),
            "SpamFilter:Rspamd:Url must be an http or https address without credentials, query or fragment.",
        );
        problems.add_unless(
            self.learn_url.is_none() || self.learn_url().is_some(),
            "SpamFilter:Rspamd:LearnUrl must be an http or https address without credentials, query or fragment.",
        );
        problems.add_unless(
            !self.password.is_set_twice(),
            "Set either SpamFilter:Rspamd:Password or SpamFilter:Rspamd:PasswordFile.",
        );
        problems.add_unless(
            !self.timeout.is_zero() && self.timeout <= LONGEST_TIMEOUT,
            "SpamFilter:Rspamd:Timeout must be more than 0 and at most 1 minute.",
        );
    }
}

fn usable_url(url: Option<&str>) -> Option<Url> {
    let url = web_url(url?)?;
    let is_plain = url.query().is_none() && url.fragment().is_none();
    (is_plain && url.username().is_empty() && url.password().is_none()).then_some(url)
}
