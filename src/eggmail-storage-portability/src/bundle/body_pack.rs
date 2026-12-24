const MAGIC: &[u8] = b"EGGBODY2";
const NO_BODY: u32 = u32::MAX;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyPack(Vec<u8>);

impl Default for BodyPack {
    fn default() -> Self {
        Self(MAGIC.to_vec())
    }
}

impl BodyPack {
    pub fn add(&mut self, body: Option<&[u8]>) {
        let length = body.map_or(NO_BODY, |body| u32::try_from(body.len()).expect("a stored body is far below 4 GiB"));
        self.0.extend_from_slice(&length.to_le_bytes());
        self.0.extend_from_slice(body.unwrap_or_default());
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.len() == MAGIC.len()
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}

pub fn read(pack: &[u8]) -> Result<Vec<Option<&[u8]>>, &'static str> {
    let mut rest = pack.strip_prefix(MAGIC).ok_or("not a body pack")?;
    let mut bodies = Vec::new();
    while !rest.is_empty() {
        let (length, after) = rest.split_first_chunk().ok_or("truncated body pack")?;
        let length = u32::from_le_bytes(*length);
        if length == NO_BODY {
            bodies.push(None);
            rest = after;
            continue;
        }

        let length = usize::try_from(length).map_err(|_| "body too large")?;
        let (body, after) = after.split_at_checked(length).ok_or("truncated body pack")?;
        bodies.push(Some(body));
        rest = after;
    }

    Ok(bodies)
}
