use crate::CalendarError;
use crate::content_line::{ContentLine, unfold};
use crate::text;

pub const LONGEST_TEXT: usize = 2 * 1024 * 1024;
const MOST_LINES: usize = 50_000;
const DEEPEST: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Component {
    pub name: String,
    pub lines: Vec<ContentLine>,
    pub children: Vec<Self>,
}

impl Component {
    pub fn new(name: &str) -> Self {
        Self { name: name.to_owned(), ..Self::default() }
    }

    pub fn parse_all(input: &str) -> Result<Vec<Self>, CalendarError> {
        if input.len() > LONGEST_TEXT {
            return Err(CalendarError::TooLarge);
        }

        let input = input.strip_prefix('\u{feff}').unwrap_or(input);
        let lines = unfold(input);
        if lines.len() > MOST_LINES {
            return Err(CalendarError::TooLarge);
        }

        let mut open: Vec<Self> = Vec::new();
        let mut finished = Vec::new();
        for line in &lines {
            let line = ContentLine::parse(line)?;
            match line.name.as_str() {
                "BEGIN" => {
                    if open.len() >= DEEPEST {
                        return Err(CalendarError::TooDeep);
                    }

                    open.push(Self::new(&line.value.trim().to_ascii_uppercase()));
                }
                "END" => {
                    let ended = open.pop().ok_or(CalendarError::Unbalanced)?;
                    if !ended.name.eq_ignore_ascii_case(line.value.trim()) {
                        return Err(CalendarError::Unbalanced);
                    }

                    match open.last_mut() {
                        Some(parent) => parent.children.push(ended),
                        None => finished.push(ended),
                    }
                }
                _ => open.last_mut().ok_or(CalendarError::Unbalanced)?.lines.push(line),
            }
        }

        if !open.is_empty() {
            return Err(CalendarError::Unbalanced);
        }

        if finished.is_empty() { Err(CalendarError::Empty) } else { Ok(finished) }
    }

    pub fn parse(input: &str, name: &str) -> Result<Self, CalendarError> {
        Self::parse_all(input)?.into_iter().find(|component| component.name == name).ok_or(CalendarError::Empty)
    }

    pub fn to_text(&self) -> String {
        let mut output = String::new();
        self.write(&mut output);
        output
    }

    fn write(&self, output: &mut String) {
        ContentLine::new("BEGIN", self.name.as_str()).write(output);
        self.lines.iter().for_each(|line| line.write(output));
        self.children.iter().for_each(|child| child.write(output));
        ContentLine::new("END", self.name.as_str()).write(output);
    }

    pub fn first(&self, name: &str) -> Option<&ContentLine> {
        self.all(name).next()
    }

    pub fn all(&self, name: &str) -> impl Iterator<Item = &ContentLine> {
        self.lines.iter().filter(move |line| line.name == name)
    }

    pub fn text_of(&self, name: &str) -> Option<String> {
        self.first(name).map(|line| text::unescape(&line.value)).filter(|value| !value.trim().is_empty())
    }

    pub fn remove(&mut self, name: &str) {
        self.lines.retain(|line| line.name != name);
    }

    pub fn set(&mut self, line: ContentLine) {
        match self.lines.iter_mut().find(|known| known.name == line.name) {
            Some(known) => *known = line,
            None => self.lines.push(line),
        }
    }

    pub fn set_text(&mut self, name: &str, value: Option<&str>) {
        match value.filter(|value| !value.trim().is_empty()) {
            Some(value) => self.set(ContentLine::new(name, text::escape(value))),
            None => self.remove(name),
        }
    }
}
