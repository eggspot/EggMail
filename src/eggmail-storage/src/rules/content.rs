use crate::options::ContentOptions;
use crate::records::MessageContent;
use crate::text;

pub fn prepare(options: &ContentOptions, mut content: MessageContent) -> MessageContent {
    if !options.store_subject {
        content.subject = None;
    }

    for body in [&mut content.text, &mut content.html].into_iter().flatten() {
        if let Some(kept) = text::truncate(body, options.max_stored_body_bytes).map(str::len) {
            body.truncate(kept);
            content.truncated = true;
        }
    }

    content
}
