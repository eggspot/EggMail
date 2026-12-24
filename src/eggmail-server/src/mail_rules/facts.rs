use std::cell::OnceCell;

use eggmail_mime::{ExtractedContent, MimeMessage, encoded_words};

use crate::mailboxes::mail_content::MailContent;
use crate::mailboxes::visible_text::visible_text;

const LONGEST_BODY: usize = 256 * 1024;
const LONGEST_HEADER: usize = 32 * 1024;
const LIST_HEADERS: [&str; 3] = ["List-Id", "List-Unsubscribe", "List-Post"];

pub struct MessageFacts<'m> {
    content: &'m MailContent,
    envelope_sender: Option<&'m str>,
    is_external: bool,
    body: OnceCell<String>,
}

impl<'m> MessageFacts<'m> {
    pub fn new(content: &'m MailContent, envelope_sender: Option<&'m str>, is_external: bool) -> Self {
        Self { content, envelope_sender, is_external, body: OnceCell::new() }
    }

    pub fn from(&self) -> impl Iterator<Item = &str> {
        let shown = self.content.addresses.from.iter();
        let shown = shown.flat_map(|entry| entry.name.as_deref().into_iter().chain([entry.address.as_str()]));
        shown.chain(self.envelope_sender)
    }

    pub fn recipients(&self) -> impl Iterator<Item = &str> {
        let entries = self.content.addresses.recipients();
        entries.flat_map(|entry| entry.name.as_deref().into_iter().chain([entry.address.as_str()]))
    }

    pub fn subject(&self) -> &str {
        self.content.subject.as_deref().unwrap_or_default()
    }

    pub fn body(&self) -> &str {
        self.body.get_or_init(|| {
            let message = MimeMessage::parse(&self.content.raw);
            visible_text(&ExtractedContent::extract(&message, LONGEST_BODY))
        })
    }

    pub fn header(&self, name: &str) -> Vec<String> {
        let message = MimeMessage::parse(&self.content.raw);
        let named = message.headers().iter().filter(|header| header.name().eq_ignore_ascii_case(name));
        named.map(|header| encoded_words::decode(&header.value_up_to(LONGEST_HEADER)).into_owned()).collect()
    }

    pub fn file_names(&self) -> impl Iterator<Item = &str> {
        self.content.file_names.iter().map(String::as_str)
    }

    pub fn has_attachment(&self) -> bool {
        self.content.has_attachment()
    }

    pub fn is_external(&self) -> bool {
        self.is_external
    }

    pub fn is_from_list(&self) -> bool {
        let message = MimeMessage::parse(&self.content.raw);
        LIST_HEADERS.iter().any(|name| message.headers().first_named(name).is_some())
    }

    pub fn size(&self) -> u64 {
        self.content.raw.len() as u64
    }
}
