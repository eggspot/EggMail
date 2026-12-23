use eggmail_mime::date;
use time::Date;

use super::numbers;
use crate::command::{Command, Criterion, DateField, DateRelation, Numbering};
use crate::flags::SystemFlags;
use crate::tokens::{Parsed, SyntaxError, Tokens};

const MAX_DEPTH: usize = 100;

pub(super) fn search(tokens: &mut Tokens, numbering: Numbering) -> Parsed<Command> {
    if tokens.skip("CHARSET ") {
        let charset = tokens.astring()?;
        if !["UTF-8", "US-ASCII"].iter().any(|known| known.eq_ignore_ascii_case(&charset)) {
            tokens.skip_rest();
            return Ok(Command::SearchInUnknownCharset);
        }

        tokens.space()?;
    }

    let mut criteria = vec![criterion(tokens, 0)?];
    while tokens.peek().is_some() {
        tokens.space()?;
        criteria.push(criterion(tokens, 0)?);
    }

    Ok(Command::Search { numbering, criterion: Criterion::All(criteria) })
}

fn criterion(tokens: &mut Tokens, depth: usize) -> Parsed<Criterion> {
    if depth > MAX_DEPTH {
        return Err(SyntaxError("The search has too many levels"));
    }

    match tokens.peek() {
        Some(b'(') => return tokens.list(|tokens| criterion(tokens, depth + 1)).map(Criterion::All),
        Some(b'*' | b'0'..=b'9') => {
            return Ok(Criterion::Messages { set: numbers(tokens)?, numbering: Numbering::Sequence });
        }
        _ => {}
    }

    let name = tokens.name()?;
    if let Some(criterion) = without_argument(&name) {
        return Ok(criterion);
    }

    tokens.space()?;
    Ok(match name.as_str() {
        "NOT" => not(criterion(tokens, depth + 1)?),
        "OR" => {
            let first = criterion(tokens, depth + 1)?;
            tokens.space()?;
            Criterion::Either(Box::new(first), Box::new(criterion(tokens, depth + 1)?))
        }
        "UID" => Criterion::Messages { set: numbers(tokens)?, numbering: Numbering::Uid },
        "KEYWORD" => Criterion::Keyword(tokens.atom()?),
        "UNKEYWORD" => not(Criterion::Keyword(tokens.atom()?)),
        "LARGER" => Criterion::LargerThan(tokens.number64()?),
        "SMALLER" => Criterion::SmallerThan(tokens.number64()?),
        "TEXT" | "BODY" => Criterion::Words(tokens.astring()?),
        "HEADER" => {
            let name = tokens.astring()?;
            tokens.space()?;
            Criterion::Header { name, text: tokens.astring()? }
        }
        "SUBJECT" | "FROM" | "TO" | "CC" | "BCC" => Criterion::Header { name, text: tokens.astring()? },
        "MODSEQ" => modified_since(tokens)?,
        name => {
            let (field, relation) =
                date_criterion(name).ok_or(SyntaxError("This search criterion is not known"))?;
            Criterion::Date { field, relation, date: search_date(tokens)? }
        }
    })
}

fn not(criterion: Criterion) -> Criterion {
    Criterion::Not(Box::new(criterion))
}

fn without_argument(name: &str) -> Option<Criterion> {
    Some(match name {
        "ALL" | "OLD" => Criterion::Everything,
        "NEW" | "RECENT" => not(Criterion::Everything),
        "ANSWERED" => Criterion::Flag(SystemFlags::ANSWERED),
        "UNANSWERED" => not(Criterion::Flag(SystemFlags::ANSWERED)),
        "DELETED" => Criterion::Flag(SystemFlags::DELETED),
        "UNDELETED" => not(Criterion::Flag(SystemFlags::DELETED)),
        "DRAFT" => Criterion::Flag(SystemFlags::DRAFT),
        "UNDRAFT" => not(Criterion::Flag(SystemFlags::DRAFT)),
        "FLAGGED" => Criterion::Flag(SystemFlags::FLAGGED),
        "UNFLAGGED" => not(Criterion::Flag(SystemFlags::FLAGGED)),
        "SEEN" => Criterion::Flag(SystemFlags::SEEN),
        "UNSEEN" => not(Criterion::Flag(SystemFlags::SEEN)),
        _ => return None,
    })
}

fn date_criterion(name: &str) -> Option<(DateField, DateRelation)> {
    let (field, relation) = match name.strip_prefix("SENT") {
        Some(relation) => (DateField::Sent, relation),
        None => (DateField::Received, name),
    };
    let relation = match relation {
        "BEFORE" => DateRelation::Before,
        "ON" => DateRelation::On,
        "SINCE" => DateRelation::Since,
        _ => return None,
    };
    Some((field, relation))
}

fn search_date(tokens: &mut Tokens) -> Parsed<Date> {
    let text = tokens.astring()?;
    let is_plain = text.split('-').count() == 3 && !text.contains(' ');
    date::parse(&format!("{} 00:00:00 +0000", text.replace('-', " ")))
        .filter(|_| is_plain)
        .map(|parsed| parsed.date())
        .ok_or(SyntaxError("The date is not valid"))
}

fn modified_since(tokens: &mut Tokens) -> Parsed<Criterion> {
    if tokens.peek() == Some(b'"') {
        tokens.quoted()?;
        tokens.space()?;
        tokens.name()?;
        tokens.space()?;
    }

    tokens.number64().map(Criterion::ModifiedSince)
}
