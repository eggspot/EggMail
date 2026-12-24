use std::sync::Arc;

use eggmail_core::EmailAddress;
use eggmail_mime::header_list::find_body_offset;
use eggmail_mime::{
    AddressItem, AddressList, Attachment, HeaderId, HeaderList, Mailbox, MessageBuilder, MessageBuilderOptions,
    MimeError, MimeLimits, encoded_words,
};
use eggmail_testkit::ManualClock;
use time::macros::datetime;

const FIELD_SEPARATOR: u8 = 0xFF;
const LONGEST_LINE: usize = 998;
const LONGEST_SUBJECT_VALUE: usize = 1 << 20;
const FALLBACK_SENDER: &str = "sender@example.com";
const HEADERS_OF_THE_BUILDER: [&str; 16] = [
    "Date",
    "From",
    "Sender",
    "Reply-To",
    "To",
    "Cc",
    "Bcc",
    "Subject",
    "Message-ID",
    "In-Reply-To",
    "References",
    "MIME-Version",
    "Content-Type",
    "Content-Transfer-Encoding",
    "Content-Disposition",
    "Content-ID",
];

struct Order<'a> {
    fields: Vec<&'a [u8]>,
}

impl<'a> Order<'a> {
    fn read(input: &'a [u8]) -> Self {
        Self { fields: input.split(|byte| *byte == FIELD_SEPARATOR).collect() }
    }

    fn has_flag(&self, bit: u8) -> bool {
        self.bytes(0).first().is_some_and(|flags| flags & bit != 0)
    }

    fn allows_utf8_headers(&self) -> bool {
        self.has_flag(1)
    }

    fn allows_eight_bit_body(&self) -> bool {
        self.has_flag(2)
    }

    fn bytes(&self, index: usize) -> &'a [u8] {
        self.fields.get(index).copied().unwrap_or_default()
    }

    fn text(&self, index: usize) -> Option<String> {
        Some(String::from_utf8_lossy(self.bytes(index)).into_owned()).filter(|text| !text.is_empty())
    }

    fn builder(&self) -> Result<MessageBuilder, MimeError> {
        let mut builder = MessageBuilder::new(MessageBuilderOptions {
            message_id_domain: "mail.example.com".to_owned(),
            clock: Arc::new(ManualClock::starting_at(datetime!(2026-10-13 12:00 UTC))),
            allow_utf8_headers: self.allows_utf8_headers(),
            allow_eight_bit_body: self.allows_eight_bit_body(),
            ..MessageBuilderOptions::default()
        });
        builder.include_bcc_header = self.has_flag(4);
        builder.from = Some(self.sender()?);
        builder.to = self.text(3).and_then(|to| Mailbox::parse(&to)).into_iter().collect();
        builder.subject = self.text(4);
        builder.text_body = self.text(5);
        builder.html_body = self.text(6);
        builder.message_id = self.text(7);
        builder.in_reply_to = self.text(8);
        builder.references = self.text(9).into_iter().collect();
        if let Some(name) = self.text(10) {
            builder.add_header(&name, &self.text(11).unwrap_or_default())?;
        }

        if let Some(file_name) = self.text(12) {
            let content_type = self.text(13).unwrap_or_else(|| "application/octet-stream".to_owned());
            let mut attachment = Attachment::new(&file_name, &content_type, self.bytes(14).to_vec())?;
            attachment.is_inline = self.has_flag(8);
            attachment.content_id = self.text(15);
            builder.attachments.push(attachment);
        }

        Ok(builder)
    }

    fn sender(&self) -> Result<Mailbox, MimeError> {
        match self.text(1).and_then(|sender| Mailbox::parse(&sender)) {
            Some(sender) => Ok(sender),
            None => {
                let address = EmailAddress::parse(FALLBACK_SENDER, false).expect("an address");
                Mailbox::new(self.text(2).as_deref(), address)
            }
        }
    }
}

pub fn build_message(input: &[u8]) -> Option<Vec<u8>> {
    let message = Order::read(input).builder().ok()?.build().ok()?;
    Some(message.content)
}

pub(crate) fn run(input: &[u8]) {
    let order = Order::read(input);
    let Ok(builder) = order.builder() else {
        return;
    };
    let Ok(message) = builder.build() else {
        return;
    };
    check_lines(&message.content);
    let (header, body) = message.content.split_at(find_body_offset(&message.content));
    assert!(order.allows_utf8_headers() || header.is_ascii(), "8-bit header without being allowed");
    assert!(order.allows_eight_bit_body() || body.is_ascii(), "8-bit body without being allowed");
    let headers = HeaderList::parse(&message.content);
    check_names(&headers, &builder);
    check_subject(&headers, builder.subject.as_deref());
    check_sender(&headers, builder.from.as_ref().expect("the sender of the order"));
}

fn check_lines(message: &[u8]) {
    for line in message.split_inclusive(|byte| *byte == b'\n') {
        let shown = line.escape_ascii();
        let Some(line) = line.strip_suffix(b"\r\n") else {
            panic!("a line without CRLF: {shown}");
        };
        assert!(!line.contains(&b'\r') && !line.contains(&b'\0'), "bare CR or NUL in {shown}");
        assert!(line.len() <= LONGEST_LINE, "a line of {} bytes", line.len());
    }
}

fn check_names(headers: &HeaderList<'_>, builder: &MessageBuilder) {
    assert!(!headers.has_malformed_headers(), "a header line without a colon");
    let custom = builder.custom_headers().first().map(|(name, _)| name.as_str());
    let is_ours = |name: &str| HEADERS_OF_THE_BUILDER.iter().any(|known| known.eq_ignore_ascii_case(name));
    for header in headers.iter() {
        let name = header.name();
        let is_custom = custom.is_some_and(|custom| custom.eq_ignore_ascii_case(&name));
        assert!(is_custom || is_ours(&name), "nobody asked for the header {name}");
    }

    assert_eq!(headers.count_of(HeaderId::From), 1);
    assert_eq!(headers.count_of(HeaderId::MessageId), 1);
    assert_eq!(headers.count_of(HeaderId::Subject), usize::from(builder.subject.is_some()));
    if let Some(custom) = custom.filter(|name| !is_ours(name)) {
        assert_eq!(headers.count_named(custom), 1, "{custom}");
    }
}

fn check_subject(headers: &HeaderList<'_>, subject: Option<&str>) {
    if let (Some(subject), Some(header)) = (subject, headers.first(HeaderId::Subject)) {
        let value = header.value_up_to(LONGEST_SUBJECT_VALUE);
        assert_eq!(words_of(&encoded_words::decode(&value)), words_of(subject), "the subject does not read back");
    }
}

fn check_sender(headers: &HeaderList<'_>, sender: &Mailbox) {
    let limits = MimeLimits::default();
    let header = headers.first(HeaderId::From).expect("one From header");
    if header.unfolded_value_bytes().len() > limits.max_header_value_bytes {
        return;
    }

    let list = AddressList::from_header(header, &limits);
    let [AddressItem::Mailbox(read)] = list.items() else {
        panic!("From is not one mailbox: {}", header.value());
    };
    assert!(read.is_valid(), "From is not valid: {}", header.value());
    assert_eq!(read.addr_spec(), sender.addr_spec(), "the address does not read back");
    let name_of = |mailbox: &Mailbox| words_of(mailbox.display_name().unwrap_or_default());
    assert_eq!(name_of(read), name_of(sender), "the name does not read back");
}

fn words_of(text: &str) -> String {
    let words: Vec<&str> = text.split([' ', '\t', '\r', '\n']).filter(|word| !word.is_empty()).collect();
    words.join(" ")
}
