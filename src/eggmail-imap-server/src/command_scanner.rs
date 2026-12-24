#[cfg(test)]
mod tests;

use crate::tokens::is_tag_byte;

const UNTAGGED: &str = "*";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scanned {
    Unfinished,
    Literal { size: u64, is_synchronizing: bool },
    Complete { length: usize },
}

#[derive(Debug, Default)]
pub(crate) struct CommandScanner {
    line_start: usize,
    searched_to: usize,
}

impl CommandScanner {
    pub(crate) fn line_start(&self) -> usize {
        self.line_start
    }

    pub(crate) fn scan(&mut self, buffered: &[u8]) -> Scanned {
        let unsearched = buffered.get(self.searched_to..).unwrap_or_default();
        let Some(end) = memchr::memchr(b'\n', unsearched) else {
            self.searched_to = self.searched_to.max(buffered.len());
            return Scanned::Unfinished;
        };
        let line_end = self.searched_to + end;
        let line = &buffered[self.line_start..line_end];
        let literal = announced_literal(line.strip_suffix(b"\r").unwrap_or(line));
        self.move_to(line_end + 1);
        match literal {
            Some((size, is_synchronizing)) => Scanned::Literal { size, is_synchronizing },
            None => Scanned::Complete { length: self.line_start },
        }
    }

    pub(crate) fn accept_literal(&mut self, size: usize) {
        self.move_to(self.line_start + size);
    }

    fn move_to(&mut self, position: usize) {
        self.line_start = position;
        self.searched_to = position;
    }
}

fn announced_literal(line: &[u8]) -> Option<(u64, bool)> {
    let line = line.strip_suffix(b"}")?;
    let (line, is_synchronizing) = line.strip_suffix(b"+").map_or((line, true), |line| (line, false));
    let digits = line.iter().rev().take_while(|byte| byte.is_ascii_digit()).count();
    let (before, digits) = line.split_at(line.len() - digits);
    let size = std::str::from_utf8(digits).ok().filter(|digits| !digits.is_empty())?;
    before.ends_with(b"{").then(|| (size.parse().unwrap_or(u64::MAX), is_synchronizing))
}

fn words(command: &[u8]) -> impl Iterator<Item = &[u8]> {
    command.split(|byte| matches!(byte, b' ' | b'\r' | b'\n'))
}

pub(crate) fn tag_of(command: &[u8]) -> String {
    let tag = words(command).next().unwrap_or_default();
    match std::str::from_utf8(tag) {
        Ok(text) if !text.is_empty() && tag.iter().all(|byte| is_tag_byte(*byte)) => text.to_owned(),
        _ => UNTAGGED.to_owned(),
    }
}

pub(crate) fn appends_message(command: &[u8]) -> bool {
    words(command).nth(1).is_some_and(|name| name.eq_ignore_ascii_case(b"APPEND"))
}
