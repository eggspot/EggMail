use aws_lc_rs::aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use aws_lc_rs::agreement::{ECDH_P256, PrivateKey, UnparsedPublicKey, agree};
use aws_lc_rs::error::Unspecified;
use aws_lc_rs::hkdf::{HKDF_SHA256, KeyType, Prk, Salt};
use aws_lc_rs::rand;

pub const CLIENT_KEY_BYTES: usize = 65;
pub const AUTH_SECRET_BYTES: usize = 16;
pub const LONGEST_CONTENT: usize = 3000;
const SALT_BYTES: usize = 16;
const SHARED_BYTES: usize = 32;
const KEY_BYTES: usize = 16;
const NONCE_BYTES: usize = 12;
const RECORD_SIZE: u32 = 4096;
const LAST_RECORD: u8 = 2;

#[derive(Clone, Copy)]
struct Length(usize);

impl KeyType for Length {
    fn len(&self) -> usize {
        self.0
    }
}

pub fn encrypt(content: &[u8], client_key: &[u8], auth_secret: &[u8]) -> Result<Vec<u8>, Unspecified> {
    let mut salt = [0; SALT_BYTES];
    rand::fill(&mut salt)?;
    let key = PrivateKey::generate(&ECDH_P256)?;
    encrypt_with(content, client_key, auth_secret, &key, &salt)
}

fn encrypt_with(
    content: &[u8],
    client_key: &[u8],
    auth_secret: &[u8],
    own_key: &PrivateKey,
    salt: &[u8; SALT_BYTES],
) -> Result<Vec<u8>, Unspecified> {
    let own_public = own_key.compute_public_key()?;
    let own_public = own_public.as_ref();
    let peer = UnparsedPublicKey::new(&ECDH_P256, client_key);
    let combined: Prk = agree(own_key, peer, Unspecified, |secret| {
        Ok(Salt::new(HKDF_SHA256, auth_secret).extract(secret))
    })?;
    let mut shared = [0; SHARED_BYTES];
    combined.expand(&[b"WebPush: info\0", client_key, own_public], Length(SHARED_BYTES))?.fill(&mut shared)?;
    let content_secret = Salt::new(HKDF_SHA256, salt).extract(&shared);
    let (mut key, mut nonce) = ([0; KEY_BYTES], [0; NONCE_BYTES]);
    content_secret.expand(&[b"Content-Encoding: aes128gcm\0"], Length(KEY_BYTES))?.fill(&mut key)?;
    content_secret.expand(&[b"Content-Encoding: nonce\0"], Length(NONCE_BYTES))?.fill(&mut nonce)?;

    let mut record = Vec::with_capacity(content.len() + 1 + AES_128_GCM.tag_len());
    record.extend_from_slice(content);
    record.push(LAST_RECORD);
    LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &key)?).seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::empty(),
        &mut record,
    )?;

    let mut message = Vec::with_capacity(SALT_BYTES + 5 + own_public.len() + record.len());
    message.extend_from_slice(salt);
    message.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    message.push(u8::try_from(own_public.len()).map_err(|_| Unspecified)?);
    message.extend_from_slice(own_public);
    message.extend_from_slice(&record);
    Ok(message)
}

#[cfg(test)]
mod tests;
