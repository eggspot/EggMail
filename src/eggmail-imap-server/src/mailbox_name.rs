#[cfg(test)]
mod tests;

use eggmail_mime::modified_utf7::decode;

pub(crate) const SEPARATOR: char = '/';
pub(crate) const INBOX: &str = "INBOX";

pub(crate) fn of_client(name: &str) -> Option<String> {
    let decoded = decode(name)?;
    let is_inbox = |first: &str| first.eq_ignore_ascii_case(INBOX);
    Some(match decoded.split_once(SEPARATOR) {
        None if is_inbox(&decoded) => INBOX.to_owned(),
        Some((first, below)) if is_inbox(first) => format!("{INBOX}{SEPARATOR}{below}"),
        _ => decoded,
    })
}

fn is_wildcard(c: char) -> bool {
    matches!(c, '*' | '%')
}

pub(crate) fn matches(pattern: &str, name: &str) -> bool {
    let name: Vec<char> = name.chars().collect();
    if pattern.chars().filter(|c| !is_wildcard(*c)).count() > name.len() {
        return false;
    }

    let mut previous = None;
    let mut reached = vec![false; name.len() + 1];
    reached[0] = true;
    for wanted in pattern.chars() {
        let adds_nothing = matches!((previous, wanted), (Some('*'), '*' | '%') | (Some('%'), '%'));
        if adds_nothing {
            continue;
        }

        previous = Some(wanted);
        let mut next = vec![false; name.len() + 1];
        match wanted {
            '*' | '%' => {
                for position in 0..=name.len() {
                    let passes = |c: char| wanted == '*' || c != SEPARATOR;
                    let continues = position > 0 && next[position - 1] && passes(name[position - 1]);
                    next[position] = reached[position] || continues;
                }
            }
            _ => {
                for (position, c) in name.iter().enumerate() {
                    next[position + 1] = reached[position] && *c == wanted;
                }
            }
        }

        reached = next;
    }

    reached[name.len()]
}
