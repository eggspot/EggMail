use std::error::Error;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecretPurpose {
    DkimKey,
    WebhookSecret,
    TlsPrivateKey,
    AcmeAccountKey,
    RelayPassword,
    AuthThrottleKey,
    VerpKey,
    ImportConnection,
    ObjectEncryptionKey,
    GatewaySecret,
    HeldMail,
    SecondFactor,
    IdentityProvider,
    PushKey,
    UnsubscribeKey,
}

impl SecretPurpose {
    pub const ALL: [Self; 15] = [
        Self::DkimKey,
        Self::WebhookSecret,
        Self::TlsPrivateKey,
        Self::AcmeAccountKey,
        Self::RelayPassword,
        Self::AuthThrottleKey,
        Self::VerpKey,
        Self::ImportConnection,
        Self::ObjectEncryptionKey,
        Self::GatewaySecret,
        Self::HeldMail,
        Self::SecondFactor,
        Self::IdentityProvider,
        Self::PushKey,
        Self::UnsubscribeKey,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::DkimKey => "EggMail.Secrets.DkimKey.v1",
            Self::WebhookSecret => "EggMail.Secrets.WebhookSecret.v1",
            Self::TlsPrivateKey => "EggMail.Secrets.TlsPrivateKey.v1",
            Self::AcmeAccountKey => "EggMail.Secrets.AcmeAccountKey.v1",
            Self::RelayPassword => "EggMail.Secrets.RelayPassword.v1",
            Self::AuthThrottleKey => "EggMail.Secrets.AuthThrottleKey.v1",
            Self::VerpKey => "EggMail.Secrets.VerpKey.v1",
            Self::ImportConnection => "EggMail.Secrets.ImportConnection.v1",
            Self::ObjectEncryptionKey => "EggMail.Secrets.ObjectEncryptionKey.v1",
            Self::GatewaySecret => "EggMail.Secrets.GatewaySecret.v1",
            Self::HeldMail => "EggMail.Secrets.HeldMail.v1",
            Self::SecondFactor => "EggMail.Secrets.SecondFactor.v1",
            Self::IdentityProvider => "EggMail.Secrets.IdentityProvider.v1",
            Self::PushKey => "EggMail.Secrets.PushKey.v1",
            Self::UnsubscribeKey => "EggMail.Secrets.UnsubscribeKey.v1",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretError {
    UnknownKey,
    Damaged,
    Unavailable,
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnknownKey => "the key that protects this secret is not in the key ring",
            Self::Damaged => "the protected secret is damaged or belongs to another purpose",
            Self::Unavailable => "the key ring cannot be read",
        })
    }
}

impl Error for SecretError {}

pub trait SecretProtector: Send + Sync {
    fn protect(&self, plaintext: &[u8], purpose: SecretPurpose) -> Result<Vec<u8>, SecretError>;

    fn unprotect(&self, protected: &[u8], purpose: SecretPurpose) -> Result<Vec<u8>, SecretError>;
}
