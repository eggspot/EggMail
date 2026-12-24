#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SmtpStage {
    Connect,
    Handshake,
    MailFrom,
    RcptTo,
    Data,
    EndOfData,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteReply<'a> {
    pub code: u16,
    pub enhanced_code: Option<&'a str>,
    pub text: &'a str,
}

impl RemoteReply<'_> {
    pub fn enhanced_status(&self) -> Option<EnhancedStatus> {
        self.enhanced_code.and_then(EnhancedStatus::parse).or_else(|| EnhancedStatus::parse_leading(self.text))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnhancedStatus {
    pub class: u16,
    pub subject: u16,
    pub detail: u16,
}

impl EnhancedStatus {
    pub fn parse(text: &str) -> Option<Self> {
        let (status, rest) = Self::split_from(text.trim())?;
        rest.is_empty().then_some(status)
    }

    pub fn parse_leading(text: &str) -> Option<Self> {
        let (status, rest) = Self::split_from(text.trim_start())?;
        let continues = rest.starts_with(|next: char| next.is_ascii_alphanumeric() || next == '.');
        (!continues).then_some(status)
    }

    fn split_from(text: &str) -> Option<(Self, &str)> {
        let (class, rest) = split_number(text)?;
        if !matches!(class, 2 | 4 | 5) || !text[1..].starts_with('.') {
            return None;
        }

        let (subject, rest) = split_number(rest.strip_prefix('.')?)?;
        let (detail, rest) = split_number(rest.strip_prefix('.')?)?;
        Some((Self { class, subject, detail }, rest))
    }
}

fn split_number(text: &str) -> Option<(u16, &str)> {
    const MAX_DIGITS: usize = 3;
    let digits = text.bytes().take(MAX_DIGITS).take_while(u8::is_ascii_digit).count();
    let (number, rest) = text.split_at(digits);
    Some((number.parse().ok()?, rest))
}
