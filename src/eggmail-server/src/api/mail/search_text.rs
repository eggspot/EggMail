#[cfg(test)]
mod tests;

use eggmail_storage::records::MailQuery;
use time::OffsetDateTime;

use crate::api::query::parse_time;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Everywhere,
    Folder(String),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SearchText {
    pub words: String,
    pub from: Option<String>,
    pub has_attachment: Option<bool>,
    pub is_seen: Option<bool>,
    pub is_flagged: Option<bool>,
    pub after: Option<OffsetDateTime>,
    pub before: Option<OffsetDateTime>,
    pub label: Option<String>,
    pub place: Option<Place>,
}

struct Token {
    text: String,
    starts_quoted: bool,
}

impl SearchText {
    pub fn parse(text: &str) -> Self {
        let mut search = Self::default();
        for token in tokens_of(text) {
            let is_operator = !token.starts_quoted && search.apply(&token.text);
            if !is_operator {
                if !search.words.is_empty() {
                    search.words.push(' ');
                }

                search.words.push_str(&token.text);
            }
        }

        search
    }

    pub fn into_query(self) -> (MailQuery, Option<Place>) {
        let query = MailQuery {
            text: Some(self.words).filter(|words| !words.is_empty()),
            from: self.from,
            keyword: self.label,
            is_seen: self.is_seen,
            is_flagged: self.is_flagged,
            has_attachment: self.has_attachment,
            after: self.after,
            before: self.before,
            includes_discarded: self.place == Some(Place::Everywhere),
            ..MailQuery::default()
        };
        (query, self.place)
    }

    fn apply(&mut self, token: &str) -> bool {
        let Some((name, value)) = token.split_once(':').filter(|(_, value)| !value.is_empty()) else {
            return false;
        };
        let lower = value.to_lowercase();
        match (name.to_lowercase().as_str(), lower.as_str()) {
            ("from", _) => self.from = Some(value.to_owned()),
            ("label" | "tag", _) => self.label = Some(value.to_owned()),
            ("has", "attachment" | "attachments") => self.has_attachment = Some(true),
            ("is", "unread") => self.is_seen = Some(false),
            ("is", "read") => self.is_seen = Some(true),
            ("is", "flagged" | "starred") => self.is_flagged = Some(true),
            ("in", "anywhere") => self.place = Some(Place::Everywhere),
            ("in", _) => self.place = Some(Place::Folder(value.to_owned())),
            ("after", _) => return set_time(&mut self.after, value),
            ("before", _) => return set_time(&mut self.before, value),
            _ => return false,
        }

        true
    }
}

fn set_time(time: &mut Option<OffsetDateTime>, value: &str) -> bool {
    let parsed = parse_time(value);
    *time = parsed.or(*time);
    parsed.is_some()
}

fn tokens_of(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut current: Option<Token> = None;
    let mut is_quoted = false;
    for character in text.chars() {
        if character.is_whitespace() && !is_quoted {
            tokens.extend(current.take());
            continue;
        }

        let token = current.get_or_insert_with(|| Token { text: String::new(), starts_quoted: character == '"' });
        if character == '"' {
            is_quoted = !is_quoted;
        } else {
            token.text.push(character);
        }
    }

    tokens.extend(current);
    tokens.retain(|token| !token.text.trim().is_empty());
    tokens
}
