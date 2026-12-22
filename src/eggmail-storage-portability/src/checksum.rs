use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::hmac::{Context, HMAC_SHA256, Key};
use eggmail_core::hex;

pub const HASH_LENGTH: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HashSum([u8; HASH_LENGTH]);

impl HashSum {
    pub fn of_hex(text: &str) -> Option<Self> {
        hex::decode(text).map(Self)
    }

    pub fn to_hex(self) -> String {
        hex::encode(&self.0)
    }

    pub fn add(&mut self, hash: &[u8]) {
        debug_assert_eq!(hash.len(), HASH_LENGTH, "a hash of another length is not comparable");
        let mut carry = 0;
        for (byte, added) in self.0.iter_mut().zip(hash).rev() {
            [carry, *byte] = (u16::from(*byte) + u16::from(*added) + u16::from(carry)).to_be_bytes();
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TableChecksum {
    pub rows: u64,
    pub held_rows: u64,
    pub sum: HashSum,
    pub secrets: Option<HashSum>,
}

impl TableChecksum {
    pub fn add_row(&mut self, canonical: &str) {
        self.rows += 1;
        self.sum.add(digest(&SHA256, canonical.as_bytes()).as_ref());
    }

    pub fn add_secret(&mut self, digest_key: &[u8], canonical: &str, purpose: &str, secret: &[u8]) {
        let mut context = Context::with_key(&Key::new(HMAC_SHA256, digest_key));
        for part in [canonical.as_bytes(), &[0], purpose.as_bytes(), &[0], secret] {
            context.update(part);
        }

        self.secrets.get_or_insert_default().add(context.sign().as_ref());
    }

    pub fn matches(&self, other: &Self) -> bool {
        (self.rows, self.sum) == (other.rows, other.sum)
    }
}
