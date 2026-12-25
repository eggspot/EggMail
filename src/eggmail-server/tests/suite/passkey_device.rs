use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair as _};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};

const PRESENT_AND_CHECKED: u8 = 0x05;
const HAS_CREDENTIAL: u8 = 0x40;
const CREDENTIAL: [u8; 16] = [7; 16];

pub(crate) struct PasskeyDevice {
    pair: EcdsaKeyPair,
    origin: &'static str,
    pub(crate) uses: u32,
}

impl PasskeyDevice {
    pub(crate) fn on(origin: &'static str) -> Self {
        let pair = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_ASN1_SIGNING).expect("a key can be made");
        Self { pair, origin, uses: 0 }
    }

    pub(crate) fn credential() -> String {
        URL_SAFE_NO_PAD.encode(CREDENTIAL)
    }

    pub(crate) fn register(&self, question: &Value) -> Value {
        let point = &self.pair.public_key().as_ref()[1..];
        let key =
            [&[0xa5, 1, 2, 3, 0x26, 0x20, 1, 0x21, 0x58, 32], &point[..32], &[0x22, 0x58, 32], &point[32..]].concat();
        let mut data = self.data(question, PRESENT_AND_CHECKED | HAS_CREDENTIAL, 0);
        data.extend([0; 16]);
        data.extend([0, 16]);
        data.extend(CREDENTIAL);
        data.extend(key);
        let length = u8::try_from(data.len()).expect("a short answer");
        let attestation = [b"\xa3\x63fmt\x64none\x67attStmt\xa0\x68authData\x58".as_slice(), &[length], &data].concat();
        json!({
            "token": question["token"],
            "clientData": self.client_data(question, "webauthn.create"),
            "attestation": URL_SAFE_NO_PAD.encode(attestation),
        })
    }

    pub(crate) fn answer(&mut self, question: &Value) -> Value {
        self.uses += 1;
        let data = self.data(question, PRESENT_AND_CHECKED, self.uses);
        let client_data = self.client_data(question, "webauthn.get");
        let client_hash = digest(&SHA256, &URL_SAFE_NO_PAD.decode(&client_data).expect("own text"));
        let signed = [&data, client_hash.as_ref()].concat();
        let signature = self.pair.sign(&SystemRandom::new(), &signed).expect("the key signs");
        json!({
            "credential": Self::credential(),
            "clientData": client_data,
            "authenticatorData": URL_SAFE_NO_PAD.encode(data),
            "signature": URL_SAFE_NO_PAD.encode(signature),
        })
    }

    fn data(&self, question: &Value, flags: u8, uses: u32) -> Vec<u8> {
        let site = question["siteId"].as_str().expect("the name of the site");
        let mut data = digest(&SHA256, site.as_bytes()).as_ref().to_vec();
        data.push(flags);
        data.extend(uses.to_be_bytes());
        data
    }

    fn client_data(&self, question: &Value, purpose: &str) -> String {
        let data = json!({ "type": purpose, "challenge": question["challenge"], "origin": self.origin });
        URL_SAFE_NO_PAD.encode(data.to_string())
    }
}
