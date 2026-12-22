use std::num::NonZeroU32;
use std::sync::LazyLock;

use aws_lc_rs::pbkdf2::{self, PBKDF2_HMAC_SHA256};
use aws_lc_rs::rand;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

pub const ITERATIONS: NonZeroU32 = NonZeroU32::new(600_000).expect("the number of iterations is not zero");
const SALT_BYTES: usize = 16;
const HASH_BYTES: usize = 32;
const SCHEME: &str = "pbkdf2-sha256";
const CHANGE_MARK: &str = "$change";

static HASH_OF_NOBODY: LazyLock<String> = LazyLock::new(|| hash("dummy-password-for-timing"));

pub fn hash(password: &str) -> String {
    hash_with(password, ITERATIONS)
}

pub fn hash_with(password: &str, iterations: NonZeroU32) -> String {
    let mut salt = [0; SALT_BYTES];
    rand::fill(&mut salt).expect("the operating system provides random bytes");
    let mut hash = [0; HASH_BYTES];
    pbkdf2::derive(PBKDF2_HMAC_SHA256, iterations, &salt, password.as_bytes(), &mut hash);
    format!("{SCHEME}${iterations}${}${}", STANDARD.encode(salt), STANDARD.encode(hash))
}

pub fn verify(password: &str, stored: &str) -> bool {
    StoredHash::parse(stored).is_some_and(|stored| {
        let StoredHash { iterations, salt, hash } = stored;
        pbkdf2::verify(PBKDF2_HMAC_SHA256, iterations, &salt, password.as_bytes(), &hash).is_ok()
    })
}

pub async fn verify_in_background(password: String, stored: Option<String>) -> bool {
    let check = move || match stored {
        Some(stored) => verify(&password, &stored),
        None => {
            verify(&password, &HASH_OF_NOBODY);
            false
        }
    };
    tokio::task::spawn_blocking(check).await.unwrap_or(false)
}

pub async fn hash_in_background(password: String) -> Option<String> {
    tokio::task::spawn_blocking(move || hash(&password)).await.ok()
}

pub fn needs_new_hash(stored: &str) -> bool {
    StoredHash::parse(stored).is_none_or(|stored| stored.iterations < ITERATIONS)
}

pub fn with_change_required(stored: &str) -> String {
    if requires_change(stored) { stored.to_owned() } else { format!("{stored}{CHANGE_MARK}") }
}

pub fn requires_change(stored: &str) -> bool {
    stored.ends_with(CHANGE_MARK)
}

struct StoredHash {
    iterations: NonZeroU32,
    salt: Vec<u8>,
    hash: Vec<u8>,
}

impl StoredHash {
    fn parse(stored: &str) -> Option<Self> {
        let stored = stored.strip_suffix(CHANGE_MARK).unwrap_or(stored);
        let mut parts = stored.split('$');
        let fields = (parts.next()?, parts.next()?, parts.next()?, parts.next()?, parts.next());
        let (SCHEME, iterations, salt, hash, None) = fields else {
            return None;
        };
        let (salt, hash) = (STANDARD.decode(salt).ok()?, STANDARD.decode(hash).ok()?);
        let is_usable = salt.len() >= SALT_BYTES && hash.len() == HASH_BYTES;
        is_usable.then_some(())?;
        Some(Self { iterations: iterations.parse().ok()?, salt, hash })
    }
}
