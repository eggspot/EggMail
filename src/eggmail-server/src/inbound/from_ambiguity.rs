use eggmail_core::EmailAddress;

const MAX_CANDIDATES: usize = 64;
const UNTERMINATED: &str = "?unterminated";
const LITERAL_CHARACTERS: &str = "0123456789abcdefABCDEFIPv6:.";

pub fn candidate_domains(field: &str) -> Vec<String> {
    let text: Vec<char> = field.chars().collect();
    let mut candidates = Vec::new();
    let mut is_quoted = false;
    let mut comment_depth = 0_usize;
    let mut position = 0;
    while position < text.len() && candidates.len() < MAX_CANDIDATES {
        match text[position] {
            '\\' if is_quoted || comment_depth > 0 => position += 1,
            '"' if comment_depth == 0 => is_quoted = !is_quoted,
            _ if is_quoted => {}
            '(' => comment_depth += 1,
            ')' => comment_depth = comment_depth.saturating_sub(1),
            _ if comment_depth > 0 => {}
            '<' => {
                position = skip_route(&text, position + 1);
                continue;
            }
            '@' => {
                let (domain, end) = read_domain(&text, position + 1);
                add(&mut candidates, domain);
                position = end.max(position + 1);
                continue;
            }
            _ => {}
        }

        position += 1;
    }

    if is_quoted || comment_depth > 0 {
        add(&mut candidates, UNTERMINATED.to_owned());
    }

    candidates
}

fn add(candidates: &mut Vec<String>, domain: String) {
    if !candidates.contains(&domain) {
        candidates.push(domain);
    }
}

fn read_domain(text: &[char], after_at: usize) -> (String, usize) {
    let start = skip_blanks_and_comments(text, after_at);
    let end = if text.get(start) == Some(&'[') {
        position_after(text, start, ']').unwrap_or(text.len())
    } else {
        let is_name = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '-' | '.') || *c > '\u{7f}';
        text[start..].iter().position(|c| !is_name(c)).map_or(text.len(), |length| start + length)
    };
    let name: String = text[start..end].iter().collect();
    (key_of(name.trim_end_matches('.')), end)
}

fn key_of(name: &str) -> String {
    let address = (!name.is_empty()).then(|| EmailAddress::parse(&format!("postmaster@{name}"), true));
    match address {
        Some(Ok(address)) => address.domain().to_lowercase(),
        _ => format!("?{}", name.to_lowercase()),
    }
}

fn skip_blanks_and_comments(text: &[char], start: usize) -> usize {
    let mut depth = 0_usize;
    let mut position = start;
    while let Some(character) = text.get(position) {
        match character {
            '\\' if depth > 0 => position += 1,
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            ' ' | '\t' | '\r' | '\n' => {}
            _ if depth > 0 => {}
            _ => break,
        }

        position += 1;
    }

    position.min(text.len())
}

fn skip_route(text: &[char], start: usize) -> usize {
    let mut position = skip_blanks_and_comments(text, start);
    if text.get(position) != Some(&'@') {
        return start;
    }

    let mut previous = '<';
    while let Some(&character) = text.get(position) {
        match character {
            ' ' | '\t' | '\r' | '\n' | '(' => {
                position = skip_blanks_and_comments(text, position);
                continue;
            }
            ':' => return position + 1,
            '[' if previous == '@' => {
                if let Some(end) = end_of_address_literal(text, position) {
                    previous = ']';
                    position = end;
                    continue;
                }
            }
            '@' if !matches!(previous, '<' | ',') => return start,
            '<' | '>' | '"' | '\\' | ';' => return start,
            _ => {}
        }

        previous = character;
        position += 1;
    }

    start
}

fn end_of_address_literal(text: &[char], start: usize) -> Option<usize> {
    let end = position_after(text, start, ']')?;
    let is_literal = text[start + 1..end - 1].iter().all(|character| LITERAL_CHARACTERS.contains(*character));
    is_literal.then_some(end)
}

fn position_after(text: &[char], start: usize, wanted: char) -> Option<usize> {
    text[start..].iter().position(|character| *character == wanted).map(|offset| start + offset + 1)
}
