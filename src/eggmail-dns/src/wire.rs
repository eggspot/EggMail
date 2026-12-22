use crate::records::ResponseCode;

pub const HEADER_LENGTH: usize = 12;
pub const MAX_NAME_WIRE_LENGTH: usize = 255;
pub const MAX_LABEL_LENGTH: usize = 63;
pub const MAX_NAME_TEXT_LENGTH: usize = 253;
pub const MAX_MESSAGE_LENGTH: usize = u16::MAX as usize;
pub const CLASS_IN: u16 = 1;

pub const FLAG_RESPONSE: u16 = 0x8000;
pub const FLAG_TRUNCATED: u16 = 0x0200;
pub const FLAG_RECURSION_DESIRED: u16 = 0x0100;
pub const FLAG_RECURSION_AVAILABLE: u16 = 0x0080;
pub const FLAG_AUTHENTIC_DATA: u16 = 0x0020;
pub const FLAG_CHECKING_DISABLED: u16 = 0x0010;
const OPERATION_MASK: u16 = 0x7800;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub id: u16,
    pub flags: u16,
    pub question_count: u16,
    pub answer_count: u16,
    pub authority_count: u16,
    pub additional_count: u16,
}

impl Header {
    pub fn read(packet: &[u8]) -> Option<Self> {
        let fields = packet.first_chunk::<HEADER_LENGTH>()?;
        let field = |index: usize| u16::from_be_bytes([fields[index * 2], fields[index * 2 + 1]]);
        Some(Self {
            id: field(0),
            flags: field(1),
            question_count: field(2),
            answer_count: field(3),
            authority_count: field(4),
            additional_count: field(5),
        })
    }

    pub fn has(&self, flag: u16) -> bool {
        self.flags & flag != 0
    }

    pub fn code(&self) -> ResponseCode {
        ResponseCode((self.flags & 0xF) as u8)
    }

    fn operation(&self) -> u16 {
        self.flags & OPERATION_MASK
    }
}

pub fn question(query: &[u8]) -> Option<&[u8]> {
    let question = query.get(HEADER_LENGTH..)?;
    let mut end = 0;
    loop {
        let length = usize::from(*question.get(end)?);
        end += 1 + length;
        if length == 0 {
            break;
        }

        if length > MAX_LABEL_LENGTH || end >= MAX_NAME_WIRE_LENGTH {
            return None;
        }
    }

    question.get(..end + 4)
}

pub fn is_response_to(query: &[u8], response: &[u8], case_sensitive: bool) -> bool {
    let (Some(asked), Some(answered)) = (Header::read(query), Header::read(response)) else {
        return false;
    };
    if asked.question_count != 1
        || answered.question_count != 1
        || asked.has(FLAG_RESPONSE)
        || !answered.has(FLAG_RESPONSE)
        || asked.id != answered.id
        || asked.operation() != answered.operation()
    {
        return false;
    }

    let Some(question) = question(query) else {
        return false;
    };
    let Some(echoed) = response.get(HEADER_LENGTH..HEADER_LENGTH + question.len()) else {
        return false;
    };
    if case_sensitive { question == echoed } else { question.eq_ignore_ascii_case(echoed) }
}
