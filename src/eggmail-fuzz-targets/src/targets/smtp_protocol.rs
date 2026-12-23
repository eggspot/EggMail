use eggmail_smtp_protocol::reply_parser::MAX_UNFINISHED_LENGTH;
use eggmail_smtp_protocol::{
    Capabilities, Command, CommandOptions, DataProgress, DataScanner, LineEndingViolation, ParsedReply,
    PlainCredentials, next_line, parse_reply, xtext,
};

use crate::text::latin1;

const COMMAND_OPTIONS: CommandOptions = CommandOptions { max_line_length: 512, allows_smtp_utf8: true };
const LINE_ENDING: &[u8] = b"\r\n";

pub(crate) fn run(input: &[u8]) {
    check_commands(input);
    let _ = Command::parse(input, &COMMAND_OPTIONS);
    check_replies(input);
    check_message_data(input);
    let _ = PlainCredentials::parse(input);
    let text = latin1(input);
    let _ = xtext::decode(&text);
    let _ = Capabilities::parse(text.lines());
}

fn check_commands(input: &[u8]) {
    let mut rest = input;
    while let Ok(Some(line)) = next_line(rest, COMMAND_OPTIONS.max_line_length) {
        let read = line.len() + LINE_ENDING.len();
        assert!(read <= COMMAND_OPTIONS.max_line_length, "a line of {read} bytes was accepted");
        assert!(rest[line.len()..].starts_with(LINE_ENDING), "a line ends with CRLF");
        for arrived in [read / 2, read - 1] {
            assert_eq!(next_line(&rest[..arrived], COMMAND_OPTIONS.max_line_length), Ok(None), "half a line");
        }

        let _ = Command::parse(line, &COMMAND_OPTIONS);
        rest = &rest[read..];
    }
}

fn check_replies(input: &[u8]) {
    if let ParsedReply::Complete { reply, consumed } = parse_reply(input) {
        assert!((200..=599).contains(&reply.code()), "reply code {}", reply.code());
        assert!((1..=input.len()).contains(&consumed), "{consumed} bytes were read");
        assert_eq!(parse_reply(&input[..consumed]), ParsedReply::Complete { reply: reply.clone(), consumed });
        if consumed <= MAX_UNFINISHED_LENGTH {
            assert_eq!(parse_reply(&input[..consumed - 1]), ParsedReply::NeedsMore, "a reply without its end");
        }

        assert!(!reply.to_string().is_empty());
    }
}

fn check_message_data(input: &[u8]) {
    let mut message = Vec::new();
    let mut scanner = DataScanner::new(true);
    let progress = scanner.scan(input, &mut message);
    if let Ok(DataProgress::Complete { consumed }) = progress {
        assert!(consumed <= input.len(), "more was read than there is");
    }

    let mut message_in_pieces = Vec::new();
    let mut resumed = DataScanner::new(true);
    let progress_in_pieces = scan_in_pieces(&mut resumed, input, &mut message_in_pieces);
    assert_eq!(progress_in_pieces, progress, "the result depends on how the bytes arrive");
    if progress.is_ok() {
        assert_eq!(message_in_pieces, message, "the message depends on how the bytes arrive");
        assert_eq!([scanner.bytes_written(), resumed.bytes_written()], [message.len() as u64; 2]);
    }
}

fn scan_in_pieces(
    scanner: &mut DataScanner,
    input: &[u8],
    message: &mut Vec<u8>,
) -> Result<DataProgress, LineEndingViolation> {
    let mut read = 0;
    let mut piece = 1 + input.first().map_or(0, |first| usize::from(first % 7));
    while read < input.len() {
        let end = input.len().min(read + piece);
        if let DataProgress::Complete { consumed } = scanner.scan(&input[read..end], message)? {
            return Ok(DataProgress::Complete { consumed: read + consumed });
        }

        read = end;
        piece = 1 + (piece * 5 + read) % 11;
    }

    Ok(DataProgress::NeedsMore)
}
