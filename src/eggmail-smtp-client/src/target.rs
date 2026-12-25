use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::sync::LazyLock;

use aws_lc_rs::hmac::{HMAC_SHA256, Key, sign};
use aws_lc_rs::rand::SystemRandom;
use eggmail_tls::TlsRequirements;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TlsStart {
    AfterGreeting,
    Immediately,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    pub user_name: String,
    pub password: String,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials").field("user_name", &self.user_name).finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub address: SocketAddr,
    pub local_address: Option<IpAddr>,
    pub host_name: Option<String>,
    pub tls: TlsRequirements,
    pub tls_start: TlsStart,
    pub credentials: Option<Credentials>,
}

impl Target {
    pub fn new(address: SocketAddr, tls: TlsRequirements) -> Self {
        let tls_start = TlsStart::AfterGreeting;
        Self { address, local_address: None, host_name: None, tls, tls_start, credentials: None }
    }

    pub(crate) fn pool_key(&self) -> PoolKey {
        PoolKey {
            address: self.address,
            local_address: self.local_address,
            host_name: self.host_name.clone(),
            tls: self.tls.clone(),
            tls_start: self.tls_start,
            credentials: self.credentials.as_ref().map(CredentialsFingerprint::of),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct PoolKey {
    address: SocketAddr,
    local_address: Option<IpAddr>,
    host_name: Option<String>,
    tls: TlsRequirements,
    tls_start: TlsStart,
    credentials: Option<CredentialsFingerprint>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CredentialsFingerprint {
    user_name: String,
    password_code: Vec<u8>,
}

impl CredentialsFingerprint {
    fn of(credentials: &Credentials) -> Self {
        static PROCESS_KEY: LazyLock<Key> = LazyLock::new(|| {
            Key::generate(HMAC_SHA256, &SystemRandom::new()).expect("the system provides random numbers")
        });
        let code = sign(&PROCESS_KEY, credentials.password.as_bytes());
        Self { user_name: credentials.user_name.clone(), password_code: code.as_ref().to_vec() }
    }
}

#[cfg(test)]
mod tests {
    use super::{Credentials, PoolKey, Target, TlsStart};
    use eggmail_tls::TlsRequirements;

    fn target() -> Target {
        let address = "192.0.2.1:587".parse().expect("an address");
        Target::new(address, TlsRequirements::encrypted("mx.example"))
    }

    fn key_for(user_name: &str, password: &str) -> PoolKey {
        let credentials = Credentials { user_name: user_name.to_owned(), password: password.to_owned() };
        Target { credentials: Some(credentials), ..target() }.pool_key()
    }

    #[test]
    fn passwords_of_one_user_have_different_keys_that_do_not_show_them() {
        let key = key_for("relay", "secret-one");
        assert_eq!(key, key_for("relay", "secret-one"));
        for other in [key_for("relay", "secret-two"), key_for("other", "secret-one"), target().pool_key()] {
            assert_ne!(key, other);
        }

        assert!(!format!("{key:?}").contains("secret"));
        let credentials = Credentials { user_name: "relay".to_owned(), password: "secret".to_owned() };
        assert!(!format!("{credentials:?}").contains("secret"));
    }

    #[test]
    fn everything_that_changes_the_connection_changes_the_key() {
        let key = target().pool_key();
        assert_eq!(key, target().pool_key());
        for other in [
            Target { tls: TlsRequirements::verified("mx.example"), ..target() },
            Target { tls: TlsRequirements::encrypted("other.example"), ..target() },
            Target { tls_start: TlsStart::Immediately, ..target() },
            Target { local_address: Some("192.0.2.9".parse().expect("an address")), ..target() },
            Target { host_name: Some("out.example".to_owned()), ..target() },
            Target { address: "192.0.2.1:25".parse().expect("an address"), ..target() },
        ] {
            assert_ne!(key, other.pool_key());
        }
    }
}
