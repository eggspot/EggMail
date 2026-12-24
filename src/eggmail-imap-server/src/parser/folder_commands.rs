use super::{folder, folder_named, numbers};
use crate::command::{Command, KnownState, Listing, Selecting, StatusItem};
use crate::tokens::{Parsed, SyntaxError, Tokens};

const MAX_PATTERNS: usize = 20;
const MAX_STATUS_ITEMS: usize = 20;

pub(super) fn select(tokens: &mut Tokens, is_read_only: bool) -> Parsed<Command> {
    let mut selecting =
        Selecting { folder: folder(tokens)?, is_read_only, wants_mod_sequences: false, known_state: None };
    if tokens.peek().is_some() {
        tokens.space()?;
        tokens.list(|tokens| select_parameter(tokens, &mut selecting))?;
    }

    Ok(Command::Select(selecting))
}

fn select_parameter(tokens: &mut Tokens, selecting: &mut Selecting) -> Parsed<()> {
    match tokens.name()?.as_str() {
        "CONDSTORE" => selecting.wants_mod_sequences = true,
        "QRESYNC" => {
            tokens.space()?;
            selecting.known_state = Some(known_state(tokens)?);
        }
        _ => return Err(SyntaxError("This SELECT parameter is not known")),
    }

    Ok(())
}

fn known_state(tokens: &mut Tokens) -> Parsed<KnownState> {
    tokens.expect("(", "The QRESYNC parameters are missing")?;
    let uid_validity =
        u32::try_from(tokens.number64()?).map_err(|_| SyntaxError("The UIDVALIDITY value is too large"))?;
    tokens.space()?;
    let mut known = KnownState { uid_validity, mod_sequence: tokens.number64()?, uids: None };
    if tokens.skip(" ") && tokens.peek() != Some(b'(') {
        known.uids = Some(numbers(tokens)?);
        tokens.skip(" ");
    }

    if tokens.skip("(") {
        numbers(tokens)?;
        tokens.space()?;
        numbers(tokens)?;
        tokens.expect(")", "A list is not finished")?;
    }

    tokens.expect(")", "A list is not finished")?;
    Ok(known)
}

pub(super) fn rename(tokens: &mut Tokens) -> Parsed<Command> {
    let from = folder(tokens)?;
    tokens.space()?;
    Ok(Command::Rename { from, to: folder(tokens)? })
}

pub(super) fn status(tokens: &mut Tokens) -> Parsed<Command> {
    let folder = folder(tokens)?;
    tokens.space()?;
    Ok(Command::Status { folder, items: tokens.list_up_to(MAX_STATUS_ITEMS, status_item)? })
}

fn status_item(tokens: &mut Tokens) -> Parsed<StatusItem> {
    Ok(match tokens.name()?.as_str() {
        "MESSAGES" => StatusItem::Messages,
        "RECENT" => StatusItem::Recent,
        "UIDNEXT" => StatusItem::UidNext,
        "UIDVALIDITY" => StatusItem::UidValidity,
        "UNSEEN" => StatusItem::Unseen,
        "HIGHESTMODSEQ" => StatusItem::HighestModSequence,
        _ => return Err(SyntaxError("This STATUS item is not known")),
    })
}

pub(super) fn lsub(tokens: &mut Tokens) -> Parsed<Command> {
    let reference = folder(tokens)?;
    tokens.space()?;
    let patterns = vec![pattern(tokens)?];
    Ok(Command::List(Listing { reference, patterns, is_lsub: true, only_subscribed: true, ..Listing::default() }))
}

pub(super) fn list(tokens: &mut Tokens) -> Parsed<Command> {
    let mut listing = Listing::default();
    if tokens.peek() == Some(b'(') {
        tokens.list(|tokens| selection_option(tokens, &mut listing))?;
        tokens.space()?;
    }

    if listing.matches_below && !listing.only_subscribed {
        return Err(SyntaxError("RECURSIVEMATCH needs another selection option"));
    }

    listing.reference = folder(tokens)?;
    tokens.space()?;
    listing.patterns =
        if tokens.peek() == Some(b'(') { tokens.list_up_to(MAX_PATTERNS, pattern)? } else { vec![pattern(tokens)?] };
    if tokens.peek().is_some() {
        tokens.space()?;
        tokens.expect("RETURN", "RETURN is expected here")?;
        tokens.space()?;
        tokens.list(|tokens| return_option(tokens, &mut listing))?;
    }

    Ok(Command::List(listing))
}

fn pattern(tokens: &mut Tokens) -> Parsed<String> {
    folder_named(&tokens.pattern()?)
}

fn selection_option(tokens: &mut Tokens, listing: &mut Listing) -> Parsed<()> {
    match tokens.name()?.as_str() {
        "SUBSCRIBED" => {
            listing.only_subscribed = true;
            listing.shows_subscribed = true;
        }
        "SPECIAL-USE" => listing.only_special_use = true,
        "RECURSIVEMATCH" => listing.matches_below = true,
        "REMOTE" => {}
        _ => return Err(SyntaxError("This LIST selection option is not known")),
    }

    Ok(())
}

fn return_option(tokens: &mut Tokens, listing: &mut Listing) -> Parsed<()> {
    match tokens.name()?.as_str() {
        "SUBSCRIBED" => listing.shows_subscribed = true,
        "SPECIAL-USE" | "CHILDREN" => {}
        "STATUS" => {
            tokens.space()?;
            listing.status = tokens.list_up_to(MAX_STATUS_ITEMS, status_item)?;
        }
        _ => return Err(SyntaxError("This LIST return option is not known")),
    }

    Ok(())
}
