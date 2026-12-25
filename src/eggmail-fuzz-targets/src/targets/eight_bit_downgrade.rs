use std::borrow::Cow;

use eggmail_mime::downgrade::{EightBitDowngrade, downgrade_eight_bit};
use eggmail_mime::header_list::find_body_offset;
use eggmail_mime::line_endings::{BareCr, to_crlf};
use eggmail_mime::{MimeLimits, MimeMessage, MimePart};

use crate::text::has_control;

const MOST_COMPARED_BYTES: usize = 1 << 20;

pub(crate) fn run(input: &[u8]) {
    match downgrade_eight_bit(input, &MimeLimits::default()) {
        EightBitDowngrade::NotNeeded => {}
        EightBitDowngrade::Impossible(reason) => {
            assert!(!reason.is_empty() && !has_control(&reason), "the reason goes into a bounce: {reason:?}");
        }
        EightBitDowngrade::Downgraded(downgraded) => {
            assert!(downgraded[find_body_offset(&downgraded)..].is_ascii(), "8-bit byte in the downgraded body");
            compare(MimeMessage::parse(input).root(), MimeMessage::parse(&downgraded).root(), "the message");
        }
    }
}

fn compare(before: &MimePart<'_>, after: &MimePart<'_>, path: &str) {
    let is_global_message = before.content_type().is_global_message();
    let became_a_leaf = is_global_message && !before.children().is_empty() && after.children().is_empty();
    if !before.children().is_empty() && !became_a_leaf {
        assert_eq!(before.children().len(), after.children().len(), "{path} has another number of parts");
        for (index, (before, after)) in before.children().iter().zip(after.children()).enumerate() {
            compare(before, after, &format!("{path}/{index}"));
        }

        return;
    }

    let mut expected = if became_a_leaf { Cow::Borrowed(before.body()) } else { decoded(before) };
    let mut actual = decoded(after);
    if is_global_message || before.content_type().is_text() {
        expected = with_crlf(&expected);
        actual = with_crlf(&actual);
    }

    if expected != actual {
        let at = expected.iter().zip(actual.iter()).take_while(|(expected, actual)| expected == actual).count();
        let [expected, actual] = [&expected, &actual].map(|bytes| around(bytes, at).escape_ascii().to_string());
        panic!("the content of {path} changed at byte {at}: {expected} became {actual}");
    }
}

fn decoded(part: &MimePart<'_>) -> Cow<'static, [u8]> {
    let mut content = Vec::new();
    part.decode_body_to(&mut content, MOST_COMPARED_BYTES);
    Cow::Owned(content)
}

fn with_crlf(content: &[u8]) -> Cow<'static, [u8]> {
    Cow::Owned(to_crlf(content, BareCr::ConvertToCrlf).into_owned())
}

fn around(bytes: &[u8], at: usize) -> &[u8] {
    &bytes[at.saturating_sub(8)..bytes.len().min(at + 8)]
}
