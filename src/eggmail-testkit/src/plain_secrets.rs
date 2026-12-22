use eggmail_core::{SecretError, SecretProtector, SecretPurpose};

pub struct PlainSecrets;

impl SecretProtector for PlainSecrets {
    fn protect(&self, plaintext: &[u8], purpose: SecretPurpose) -> Result<Vec<u8>, SecretError> {
        Ok([purpose.name().as_bytes(), b":", plaintext].concat())
    }

    fn unprotect(&self, protected: &[u8], purpose: SecretPurpose) -> Result<Vec<u8>, SecretError> {
        let rest = protected.strip_prefix(purpose.name().as_bytes()).and_then(|rest| rest.strip_prefix(b":"));
        rest.map(<[u8]>::to_vec).ok_or(SecretError::Damaged)
    }
}
