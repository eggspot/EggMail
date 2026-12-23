use std::path::PathBuf;

use eggmail_http_client::Url;
use eggmail_objects::Credentials;
use zeroize::Zeroizing;

use super::problems::Problems;
use super::reader::SettingsReader;
use super::tls::web_url;

const DEFAULT_CACHE_BYTES: u64 = 1 << 30;

#[derive(Clone)]
pub struct ObjectStorageSettings {
    pub endpoint: Option<String>,
    pub bucket: Option<String>,
    pub region: String,
    pub access_key_id: Option<String>,
    pub secret_access_key: Option<String>,
    pub secret_access_key_file: Option<PathBuf>,
    pub prefix: String,
    pub has_bucket_in_path: bool,
    pub cache_bytes: u64,
}

impl ObjectStorageSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            endpoint: reader.optional("ObjectStorage:Endpoint"),
            bucket: reader.optional("ObjectStorage:Bucket"),
            region: reader.value("ObjectStorage:Region", "auto".to_owned()),
            access_key_id: reader.optional("ObjectStorage:AccessKeyId"),
            secret_access_key: reader.optional("ObjectStorage:SecretAccessKey"),
            secret_access_key_file: reader.optional("ObjectStorage:SecretAccessKeyFile"),
            prefix: ending_in_a_slash(reader.value("ObjectStorage:Prefix", String::new())),
            has_bucket_in_path: reader.value("ObjectStorage:PathStyle", true),
            cache_bytes: reader.value("ObjectStorage:CacheBytes", DEFAULT_CACHE_BYTES),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.endpoint.is_some()
    }

    pub fn endpoint_url(&self) -> Option<Url> {
        let url = web_url(self.endpoint.as_deref()?)?;
        let is_plain = url.query().is_none() && url.fragment().is_none();
        (is_plain && url.username().is_empty() && url.password().is_none()).then_some(url)
    }

    pub fn credentials(&self) -> Result<Credentials, String> {
        let access_key_id = self.access_key_id.as_deref().unwrap_or_default().trim().to_owned();
        let secret = match (&self.secret_access_key, &self.secret_access_key_file) {
            (Some(secret), _) => secret.clone(),
            (None, Some(file)) => std::fs::read_to_string(file).map_err(|error| {
                format!("ObjectStorage:SecretAccessKeyFile '{}' cannot be read: {error}", file.display())
            })?,
            (None, None) => String::new(),
        };
        let secret_access_key = Zeroizing::new(secret.trim().to_owned());
        if !is_printable(&access_key_id) || !is_printable(&secret_access_key) {
            return Err("The keys of the object storage must be printable characters without spaces: check \
                        ObjectStorage:AccessKeyId and the secret access key or its file."
                .to_owned());
        }

        Ok(Credentials { access_key_id, secret_access_key })
    }

    pub(super) fn check(&self, problems: &mut Problems) {
        if !self.is_enabled() {
            let is_started = self.bucket.is_some() || self.access_key_id.is_some();
            problems.add_unless(
                !is_started,
                "ObjectStorage:Endpoint is required when ObjectStorage:Bucket or ObjectStorage:AccessKeyId is set.",
            );
            return;
        }

        problems.add_unless(
            self.endpoint_url().is_some(),
            "ObjectStorage:Endpoint must be an http or https address without credentials, query or fragment.",
        );
        problems.add_unless(
            self.bucket.as_deref().is_some_and(is_bucket_name),
            "ObjectStorage:Bucket must name the bucket (3 to 63 letters, digits, dots, hyphens and underscores).",
        );
        problems.add_unless(
            self.region.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'),
            "ObjectStorage:Region must be a region name such as auto or eu-central-1.",
        );
        problems.add_unless(
            self.access_key_id.is_some(),
            "ObjectStorage:AccessKeyId is required when ObjectStorage:Endpoint is set.",
        );
        problems.add_unless(
            self.secret_access_key.is_some() != self.secret_access_key_file.is_some(),
            "Set either ObjectStorage:SecretAccessKey or ObjectStorage:SecretAccessKeyFile.",
        );
        problems.add_unless(
            is_prefix(&self.prefix),
            "ObjectStorage:Prefix must be a path of letters, digits, dots, hyphens and underscores, such as \
             mail/production.",
        );
    }
}

fn ending_in_a_slash(prefix: String) -> String {
    let prefix = prefix.trim();
    if prefix.is_empty() || prefix.ends_with('/') { prefix.to_owned() } else { format!("{prefix}/") }
}

fn is_prefix(prefix: &str) -> bool {
    let Some(path) = prefix.strip_suffix('/') else {
        return prefix.is_empty();
    };
    path.split('/').all(|part| is_name(part) && part != "." && part != "..")
}

fn is_bucket_name(name: &str) -> bool {
    (3..=63).contains(&name.len()) && is_name(name) && name.starts_with(|c: char| c.is_ascii_alphanumeric())
}

fn is_name(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || b".-_".contains(&byte))
}

fn is_printable(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_graphic())
}
