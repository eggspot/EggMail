use std::path::PathBuf;

use super::problems::Problems;
use super::reader::SettingsReader;
use super::values::named_values;
use crate::secrets::bounce_keys;
use crate::secrets::key_wrapping::KeyWrapper;

pub const LOCAL_KEY: &str = "LocalKey";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyProtection {
    Certificate,
    Kms,
    #[default]
    None,
}

named_values!(KeyProtection {
    "Certificate" => Self::Certificate,
    "Kms" => Self::Kms,
    "None" => Self::None,
});

impl KeyProtection {
    pub fn name(self) -> &'static str {
        match self {
            Self::Certificate => "Certificate",
            Self::Kms => "Kms",
            Self::None => "None",
        }
    }
}

#[derive(Clone)]
pub struct SecretsSettings {
    pub key_protection: KeyProtection,
    pub certificate_path: Option<PathBuf>,
    pub certificate_password_file: Option<PathBuf>,
    pub kms_provider: String,
    pub kms_key_file: Option<PathBuf>,
    pub kms_key: Option<String>,
    pub bounce_key_rotation_days: u32,
}

impl SecretsSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            key_protection: reader.value("Secrets:KeyProtection", KeyProtection::None),
            certificate_path: reader.optional("Secrets:CertificatePath"),
            certificate_password_file: reader.optional("Secrets:CertificatePasswordFile"),
            kms_provider: reader.value("Secrets:KmsProvider", LOCAL_KEY.to_owned()),
            kms_key_file: reader.optional("Secrets:KmsKeyFile"),
            kms_key: reader.optional("Secrets:KmsKey"),
            bounce_key_rotation_days: reader.value("Secrets:VerpKeyRotationDays", 90),
        }
    }

    pub(super) fn check(&self, srs_max_age_days: u32, problems: &mut Problems) {
        if let Err(problem) = KeyWrapper::of_settings(self) {
            problems.add(problem);
        }

        if let Err(problem) = bounce_keys::check_rotation(self.bounce_key_rotation_days, srs_max_age_days) {
            problems.add(problem);
        }
    }
}
