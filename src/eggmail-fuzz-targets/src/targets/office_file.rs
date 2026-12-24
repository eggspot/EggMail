use eggmail_mime::office_text::OfficeTexts;

const MOST_UNPACKED: usize = 1024 * 1024;
const MOST_TEXT: usize = 4096;

pub(crate) fn run(input: &[u8]) {
    let mut texts = OfficeTexts::new(MOST_UNPACKED);
    let text = texts.text_of(input, MOST_TEXT);
    assert!(text.len() <= MOST_TEXT + MOST_UNPACKED, "more text than was unpacked");
    let again = OfficeTexts::new(MOST_UNPACKED).text_of(input, MOST_TEXT);
    assert_eq!(text, again, "the same file gives another text");
}
