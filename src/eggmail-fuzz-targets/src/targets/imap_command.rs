use bytes::Bytes;
use eggmail_imap_server::parser::parse;
use eggmail_mime::modified_utf7;

pub(crate) fn run(input: &[u8]) {
    let tag = match parse(Bytes::copy_from_slice(input)) {
        Ok(request) => Some(request.tag),
        Err(refused) => {
            assert!(!refused.reason.is_empty(), "a refused command needs a reason");
            refused.tag
        }
    };
    if let Some(tag) = tag {
        assert!(tag.bytes().all(|byte| byte.is_ascii_graphic()) && !tag.is_empty(), "the tag is {tag:?}");
        assert!(input.starts_with(tag.as_bytes()), "{tag:?} is not the tag of the command");
    }

    let text = String::from_utf8_lossy(input);
    let encoded = modified_utf7::encode(&text);
    assert!(encoded.is_ascii(), "an encoded folder name is ASCII");
    assert_eq!(modified_utf7::decode(&encoded).as_deref(), Some(&*text), "{encoded} does not read back");
    let _ = modified_utf7::decode(&text);
}
