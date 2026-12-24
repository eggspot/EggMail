use super::numbers;
use crate::command::{Command, ContentItem, FetchItem, Fetching, Numbering, Partial, SectionText};
use crate::tokens::{Parsed, SyntaxError, Tokens};

const MAX_ITEMS: usize = 100;
const MAX_FIELD_NAMES: usize = 500;
const UNKNOWN_SECTION: SyntaxError = SyntaxError("This part of a message is not known");

pub(super) fn fetch(tokens: &mut Tokens, numbering: Numbering) -> Parsed<Command> {
    let messages = numbers(tokens)?;
    tokens.space()?;
    let mut items = if tokens.peek() == Some(b'(') {
        tokens.list_up_to(MAX_ITEMS, item)?
    } else {
        match macro_items(tokens) {
            Some(items) => items,
            None => vec![item(tokens)?],
        }
    };
    if numbering == Numbering::Uid && !items.contains(&FetchItem::Uid) {
        items.insert(0, FetchItem::Uid);
    }

    let mut fetching = Fetching { messages, numbering, items, changed_since: None, reports_vanished: false };
    if tokens.peek().is_some() {
        tokens.space()?;
        tokens.list(|tokens| modifier(tokens, &mut fetching))?;
    }

    if fetching.reports_vanished && (numbering != Numbering::Uid || fetching.changed_since.is_none()) {
        return Err(SyntaxError("VANISHED needs UID FETCH and CHANGEDSINCE"));
    }

    if fetching.changed_since.is_some() && !fetching.items.contains(&FetchItem::ModSequence) {
        fetching.items.push(FetchItem::ModSequence);
    }

    Ok(Command::Fetch(fetching))
}

fn macro_items(tokens: &mut Tokens) -> Option<Vec<FetchItem>> {
    let mut items = vec![FetchItem::Flags, FetchItem::InternalDate, FetchItem::Size];
    if tokens.skip("FAST") {
        return Some(items);
    }

    if tokens.skip("ALL") {
        items.push(FetchItem::Envelope);
        return Some(items);
    }

    if tokens.skip("FULL") {
        items.extend([FetchItem::Envelope, FetchItem::BodyStructure { is_extensible: false }]);
        return Some(items);
    }

    None
}

fn modifier(tokens: &mut Tokens, fetching: &mut Fetching) -> Parsed<()> {
    match tokens.name()?.as_str() {
        "CHANGEDSINCE" => {
            tokens.space()?;
            fetching.changed_since = Some(tokens.number64()?);
        }
        "VANISHED" => fetching.reports_vanished = true,
        _ => return Err(SyntaxError("This FETCH modifier is not known")),
    }

    Ok(())
}

fn item(tokens: &mut Tokens) -> Parsed<FetchItem> {
    let whole = |label: &str, text, marks_as_seen| {
        FetchItem::Content(ContentItem {
            label: label.to_owned(),
            part: String::new(),
            text,
            partial: None,
            marks_as_seen,
        })
    };
    Ok(match tokens.name()?.as_str() {
        "UID" => FetchItem::Uid,
        "FLAGS" => FetchItem::Flags,
        "INTERNALDATE" => FetchItem::InternalDate,
        "RFC822.SIZE" => FetchItem::Size,
        "ENVELOPE" => FetchItem::Envelope,
        "BODYSTRUCTURE" => FetchItem::BodyStructure { is_extensible: true },
        "MODSEQ" => FetchItem::ModSequence,
        "RFC822" => whole("RFC822", SectionText::Everything, true),
        "RFC822.HEADER" => whole("RFC822.HEADER", SectionText::Header, false),
        "RFC822.TEXT" => whole("RFC822.TEXT", SectionText::Text, true),
        "BODY" if tokens.peek() == Some(b'[') => FetchItem::Content(content(tokens, true)?),
        "BODY" => FetchItem::BodyStructure { is_extensible: false },
        "BODY.PEEK" => FetchItem::Content(content(tokens, false)?),
        _ => return Err(SyntaxError("This FETCH item is not known")),
    })
}

fn content(tokens: &mut Tokens, marks_as_seen: bool) -> Parsed<ContentItem> {
    tokens.expect("[", "A part in brackets is expected here")?;
    let (part, text) = if tokens.skip("]") { (String::new(), SectionText::Everything) } else { section(tokens)? };
    let partial = if tokens.skip("<") { Some(partial(tokens)?) } else { None };
    let label = label_of(&part, &text, partial);
    Ok(ContentItem { label, part, text, partial, marks_as_seen })
}

fn section(tokens: &mut Tokens) -> Parsed<(String, SectionText)> {
    let name = tokens.name()?;
    let numbers: Vec<&str> = name.split('.').take_while(|part| is_part_number(part)).collect();
    let part = numbers.join(".");
    let text = name[part.len()..].trim_start_matches('.');
    let text = match text {
        "" if name == part => SectionText::Everything,
        "HEADER" => SectionText::Header,
        "TEXT" => SectionText::Text,
        "MIME" if !part.is_empty() => SectionText::MimeHeader,
        "HEADER.FIELDS" => fields(tokens, false)?,
        "HEADER.FIELDS.NOT" => fields(tokens, true)?,
        _ => return Err(UNKNOWN_SECTION),
    };
    tokens.expect("]", UNKNOWN_SECTION.0)?;
    Ok((part, text))
}

fn is_part_number(part: &str) -> bool {
    !part.starts_with('0') && part.parse::<u32>().is_ok()
}

fn fields(tokens: &mut Tokens, is_excluding: bool) -> Parsed<SectionText> {
    tokens.space()?;
    let names = tokens.list_up_to(MAX_FIELD_NAMES, Tokens::astring)?;
    let are_names = names.iter().all(|name| name.bytes().all(|byte| byte.is_ascii_graphic() && byte != b':'));
    if names.is_empty() || !are_names {
        return Err(SyntaxError("The names of header fields are not valid"));
    }

    Ok(SectionText::Fields { names, is_excluding })
}

fn partial(tokens: &mut Tokens) -> Parsed<Partial> {
    let number =
        |tokens: &mut Tokens| u32::try_from(tokens.number64()?).map_err(|_| SyntaxError("The number is too large"));
    let start = number(tokens)?;
    tokens.expect(".", "A start and a length are expected here")?;
    let length = number(tokens)?;
    tokens.expect(">", "A start and a length are expected here")?;
    if length == 0 { Err(SyntaxError("The length may not be zero")) } else { Ok(Partial { start, length }) }
}

fn label_of(part: &str, text: &SectionText, partial: Option<Partial>) -> String {
    let text_label = match text {
        SectionText::Everything => String::new(),
        SectionText::Header => "HEADER".to_owned(),
        SectionText::Text => "TEXT".to_owned(),
        SectionText::MimeHeader => "MIME".to_owned(),
        SectionText::Fields { names, is_excluding } => {
            let names: Vec<String> = names.iter().map(|name| quoted_if_needed(name)).collect();
            format!("HEADER.FIELDS{} ({})", if *is_excluding { ".NOT" } else { "" }, names.join(" "))
        }
    };
    let dot = if part.is_empty() || text_label.is_empty() { "" } else { "." };
    let origin = partial.map(|partial| format!("<{}>", partial.start)).unwrap_or_default();
    format!("BODY[{part}{dot}{text_label}]{origin}")
}

fn quoted_if_needed(name: &str) -> String {
    if name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_') && !name.is_empty() {
        name.to_owned()
    } else {
        format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
    }
}
