use std::fmt::Write as _;

use crate::load::options::LoadOptions;

const COUNTER_DIGITS: usize = 12;
const BODY_LINE: &str = "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\r\n";

pub(crate) struct NumberedMessage {
    bytes: Vec<u8>,
    counter_offset: usize,
}

impl NumberedMessage {
    pub(crate) fn new(options: &LoadOptions, size: usize, worker: usize) -> Self {
        let mut text = format!(
            "From: {}\r\nTo: rcpt0@{}\r\nSubject: load test\r\nDate: Mon, 12 Oct 2026 08:00:00 +0000\r\nMessage-ID: <",
            options.sender, options.recipient_domains[0]
        );
        let (prefix, suffix) = match &options.id_prefix {
            Some(prefix) => (format!("{prefix}."), format!("@{}", options.sender_domain())),
            None => (String::new(), format!(".{worker:04}@bench.test")),
        };
        text.push_str(&prefix);
        let counter_offset = text.len();
        let _ = write!(text, "{:0width$}{suffix}>\r\n", 0, width = COUNTER_DIGITS);
        text.push_str("MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n");
        while text.len() + BODY_LINE.len() < size {
            text.push_str(BODY_LINE);
        }

        Self { bytes: text.into_bytes(), counter_offset }
    }

    pub(crate) fn numbered(&mut self, mut number: u64) -> &[u8] {
        for digit in self.bytes[self.counter_offset..][..COUNTER_DIGITS].iter_mut().rev() {
            *digit = b'0' + (number % 10) as u8;
            number /= 10;
        }

        &self.bytes
    }

    pub(crate) fn len(&self) -> usize {
        self.bytes.len()
    }
}
