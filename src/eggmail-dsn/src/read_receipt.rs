use aws_lc_rs::rand;
use eggmail_core::{EmailAddress, hex};
use eggmail_mime::date;
use eggmail_mime::transfer_encoding::append_base64;
use time::{OffsetDateTime, UtcOffset};

use crate::text::{append_field, printable, typed_address};

const TOKEN_BYTES: usize = 12;
const LINE_ENDING: &str = "\r\n";
const LONGEST_SUBJECT: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadReceipt {
    pub reporting_program: String,
    pub reader: EmailAddress,
    pub to: EmailAddress,
    pub original_message_id: Option<String>,
    pub original_subject: Option<String>,
    pub read_at: OffsetDateTime,
    pub token: Option<String>,
}

impl ReadReceipt {
    pub fn to_bytes(&self) -> Vec<u8> {
        let token = self.token.clone().unwrap_or_else(random_token);
        let boundary = format!("=_mdn_{token}");
        let mut output = self.headers(&token, &boundary).into_bytes();
        append_text(&mut output, &boundary, &self.explanation());
        output.extend_from_slice(format!("\r\n--{boundary}\r\n{}", self.disposition()).as_bytes());
        output.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        output
    }

    fn headers(&self, token: &str, boundary: &str) -> String {
        let mut headers = String::with_capacity(512);
        append_field(&mut headers, "From", &format!("<{}>", printable(self.reader.as_str())));
        append_field(&mut headers, "To", &format!("<{}>", printable(self.to.as_str())));
        append_field(&mut headers, "Subject", "Read receipt");
        append_field(&mut headers, "Date", &date::format(self.read_at.to_offset(UtcOffset::UTC)));
        append_field(&mut headers, "Message-ID", &format!("<mdn-{token}@{}>", printable(self.reader.domain())));
        if let Some(id) = &self.original_message_id {
            append_field(&mut headers, "In-Reply-To", &printable(id));
            append_field(&mut headers, "References", &printable(id));
        }

        append_field(&mut headers, "Auto-Submitted", "auto-replied");
        append_field(&mut headers, "MIME-Version", "1.0");
        let content_type =
            format!("multipart/report; report-type=disposition-notification;\r\n\tboundary=\"{boundary}\"");
        append_field(&mut headers, "Content-Type", &content_type);
        headers.push_str(LINE_ENDING);
        headers
    }

    fn explanation(&self) -> String {
        let subject = self.original_subject.as_deref().map(printable).filter(|subject| !subject.is_empty());
        let subject: String = subject.as_deref().unwrap_or("(no subject)").chars().take(LONGEST_SUBJECT).collect();
        format!(
            "Your message \"{subject}\" to {} was displayed on {}.\r\n\r\nThis is no guarantee that it was read or \
             understood.\r\n",
            printable(self.reader.as_str()),
            date::format(self.read_at.to_offset(UtcOffset::UTC))
        )
    }

    fn disposition(&self) -> String {
        let mut part = String::with_capacity(512);
        let is_ascii = self.reader.as_str().is_ascii();
        let kind = if is_ascii { "disposition-notification" } else { "global-disposition-notification" };
        append_field(&mut part, "Content-Type", &format!("message/{kind}"));
        if !is_ascii {
            append_field(&mut part, "Content-Transfer-Encoding", "8bit");
        }

        part.push_str(LINE_ENDING);
        append_field(&mut part, "Reporting-UA", &printable(&self.reporting_program));
        append_field(&mut part, "Final-Recipient", &typed_address(self.reader.as_str()));
        if let Some(id) = &self.original_message_id {
            append_field(&mut part, "Original-Message-ID", &printable(id));
        }

        append_field(&mut part, "Disposition", "manual-action/MDN-sent-manually; displayed");
        part
    }
}

fn append_text(output: &mut Vec<u8>, boundary: &str, text: &str) {
    let head = format!(
        "--{boundary}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n"
    );
    output.extend_from_slice(head.as_bytes());
    append_base64(output, text.as_bytes());
    output.extend_from_slice(LINE_ENDING.as_bytes());
}

fn random_token() -> String {
    let mut token = [0; TOKEN_BYTES];
    rand::fill(&mut token).expect("the operating system provides random bytes");
    hex::encode(&token)
}
