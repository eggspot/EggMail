const RP_ID_HASH_BYTES: usize = 32;
const USER_PRESENT: u8 = 0x01;
const USER_VERIFIED: u8 = 0x04;
const HAS_CREDENTIAL: u8 = 0x40;
const MODEL_BYTES: usize = 16;
const LONGEST_CREDENTIAL: usize = 1023;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatorData<'a> {
    pub rp_id_hash: &'a [u8],
    pub is_user_present: bool,
    pub is_user_verified: bool,
    pub sign_count: u32,
    pub credential: Option<Credential<'a>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credential<'a> {
    pub id: &'a [u8],
    pub public_key: &'a [u8],
}

impl<'a> AuthenticatorData<'a> {
    pub fn parse(bytes: &'a [u8]) -> Option<Self> {
        let (rp_id_hash, rest) = bytes.split_at_checked(RP_ID_HASH_BYTES)?;
        let (flags, rest) = rest.split_first()?;
        let (sign_count, rest) = rest.split_at_checked(4)?;
        let credential = if flags & HAS_CREDENTIAL == 0 { None } else { Some(Credential::parse(rest)?) };
        Some(Self {
            rp_id_hash,
            is_user_present: flags & USER_PRESENT != 0,
            is_user_verified: flags & USER_VERIFIED != 0,
            sign_count: u32::from_be_bytes(sign_count.try_into().ok()?),
            credential,
        })
    }
}

impl<'a> Credential<'a> {
    fn parse(bytes: &'a [u8]) -> Option<Self> {
        let (_, rest) = bytes.split_at_checked(MODEL_BYTES)?;
        let (length, rest) = rest.split_at_checked(2)?;
        let length = usize::from(u16::from_be_bytes(length.try_into().ok()?));
        if length == 0 || length > LONGEST_CREDENTIAL {
            return None;
        }

        let (id, public_key) = rest.split_at_checked(length)?;
        Some(Self { id, public_key })
    }
}
