const MOST_NESTED: usize = 8;
const MOST_ITEMS: u64 = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cbor<'a> {
    Int(i64),
    Bytes(&'a [u8]),
    Text(&'a str),
    List(Vec<Cbor<'a>>),
    Map(Vec<(Cbor<'a>, Cbor<'a>)>),
    Flag(bool),
    Null,
}

impl<'a> Cbor<'a> {
    pub fn parse(bytes: &'a [u8]) -> Option<(Self, &'a [u8])> {
        let mut reader = Reader { rest: bytes };
        let value = reader.value(0)?;
        Some((value, reader.rest))
    }

    pub fn get(&self, key: &Self) -> Option<&Self> {
        let Self::Map(entries) = self else {
            return None;
        };
        entries.iter().find(|(name, _)| name == key).map(|(_, value)| value)
    }

    pub fn number(&self, key: i64) -> Option<&Self> {
        self.get(&Self::Int(key))
    }

    pub fn named(&self, key: &'a str) -> Option<&Self> {
        self.get(&Self::Text(key))
    }

    pub fn as_bytes(&self) -> Option<&'a [u8]> {
        if let Self::Bytes(bytes) = self { Some(bytes) } else { None }
    }

    pub fn as_int(&self) -> Option<i64> {
        if let Self::Int(number) = self { Some(*number) } else { None }
    }
}

struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.rest.split_at_checked(count)?;
        self.rest = rest;
        Some(taken)
    }

    fn argument(&mut self, short: u8) -> Option<u64> {
        let long = match short {
            0..=23 => return Some(u64::from(short)),
            24 => 1,
            25 => 2,
            26 => 4,
            27 => 8,
            _ => return None,
        };
        Some(self.take(long)?.iter().fold(0, |number, byte| (number << 8) | u64::from(*byte)))
    }

    fn value(&mut self, depth: usize) -> Option<Cbor<'a>> {
        if depth > MOST_NESTED {
            return None;
        }

        let first = self.take(1)?[0];
        let (kind, short) = (first >> 5, first & 0x1f);
        if kind == 7 {
            return match short {
                20 => Some(Cbor::Flag(false)),
                21 => Some(Cbor::Flag(true)),
                22 => Some(Cbor::Null),
                _ => None,
            };
        }

        let argument = self.argument(short)?;
        match kind {
            0 => i64::try_from(argument).ok().map(Cbor::Int),
            1 => i64::try_from(argument).ok().map(|number| Cbor::Int(-1 - number)),
            2 => self.take(usize::try_from(argument).ok()?).map(Cbor::Bytes),
            3 => std::str::from_utf8(self.take(usize::try_from(argument).ok()?)?).ok().map(Cbor::Text),
            4 if argument <= MOST_ITEMS => {
                (0..argument).map(|_| self.value(depth + 1)).collect::<Option<_>>().map(Cbor::List)
            }
            5 if argument <= MOST_ITEMS => (0..argument)
                .map(|_| Some((self.value(depth + 1)?, self.value(depth + 1)?)))
                .collect::<Option<_>>()
                .map(Cbor::Map),
            _ => None,
        }
    }
}
