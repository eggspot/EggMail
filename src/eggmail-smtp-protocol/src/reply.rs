use std::borrow::Cow;
use std::fmt;
use std::io::Write;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    code: u16,
    enhanced_code: Option<Cow<'static, str>>,
    text: Text,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Text {
    OneLine(Cow<'static, str>),
    Lines(Vec<String>),
}

impl Reply {
    pub const fn fixed(code: u16, enhanced_code: Option<&'static str>, text: &'static str) -> Self {
        assert!(is_reply_code(code), "an SMTP reply code is between 200 and 599");
        let enhanced_code = match enhanced_code {
            Some(enhanced_code) => Some(Cow::Borrowed(enhanced_code)),
            None => None,
        };
        Self { code, enhanced_code, text: Text::OneLine(Cow::Borrowed(text)) }
    }

    pub fn new(code: u16, enhanced_code: Option<&'static str>, text: impl Into<String>) -> Self {
        assert!(is_reply_code(code), "an SMTP reply code is between 200 and 599");
        let text = Text::OneLine(Cow::Owned(on_one_line(text.into())));
        Self { code, enhanced_code: enhanced_code.map(Cow::Borrowed), text }
    }

    pub fn with_lines(code: u16, enhanced_code: Option<&'static str>, lines: Vec<String>) -> Self {
        assert!(!lines.is_empty(), "an SMTP reply has at least one line");
        Self::received(code, enhanced_code.map(str::to_owned), lines.into_iter().map(on_one_line).collect())
    }

    pub(crate) fn received(code: u16, enhanced_code: Option<String>, mut lines: Vec<String>) -> Self {
        assert!(is_reply_code(code), "an SMTP reply code is between 200 and 599");
        let text = match lines.pop() {
            Some(line) if lines.is_empty() => Text::OneLine(Cow::Owned(line)),
            last => {
                lines.extend(last);
                Text::Lines(lines)
            }
        };
        Self { code, enhanced_code: enhanced_code.map(Cow::Owned), text }
    }

    pub fn code(&self) -> u16 {
        self.code
    }

    pub fn enhanced_code(&self) -> Option<&str> {
        self.enhanced_code.as_deref()
    }

    pub fn lines(&self) -> impl ExactSizeIterator<Item = &str> {
        let line_count = self.line_count();
        (0..line_count).map(|index| self.line(index))
    }

    pub fn line_count(&self) -> usize {
        match &self.text {
            Text::OneLine(_) => 1,
            Text::Lines(lines) => lines.len(),
        }
    }

    pub fn joined_lines(&self, separator: &str) -> Cow<'_, str> {
        match &self.text {
            Text::OneLine(line) => Cow::Borrowed(line),
            Text::Lines(lines) => Cow::Owned(lines.join(separator)),
        }
    }

    pub fn is_positive_completion(&self) -> bool {
        self.class() == 2
    }

    pub fn is_intermediate(&self) -> bool {
        self.class() == 3
    }

    pub fn is_transient_failure(&self) -> bool {
        self.class() == 4
    }

    pub fn is_permanent_failure(&self) -> bool {
        self.class() == 5
    }

    pub fn append_to(&self, output: &mut Vec<u8>, includes_enhanced_code: bool) {
        let enhanced_code = self.enhanced_code().filter(|_| includes_enhanced_code);
        let last_index = self.line_count() - 1;
        for (index, line) in self.lines().enumerate() {
            let separator = if index == last_index { ' ' } else { '-' };
            let _ = write!(output, "{}{separator}", self.code);
            if let Some(enhanced_code) = enhanced_code {
                output.extend_from_slice(enhanced_code.as_bytes());
                output.push(b' ');
            }

            output.extend_from_slice(line.as_bytes());
            output.extend_from_slice(b"\r\n");
        }
    }

    fn class(&self) -> u16 {
        self.code / 100
    }

    fn line(&self, index: usize) -> &str {
        match &self.text {
            Text::OneLine(line) => line,
            Text::Lines(lines) => &lines[index],
        }
    }
}

impl fmt::Display for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ", self.code)?;
        if let Some(enhanced_code) = self.enhanced_code() {
            write!(f, "{enhanced_code} ")?;
        }

        f.write_str(&self.joined_lines(" | "))
    }
}

const fn is_reply_code(code: u16) -> bool {
    200 <= code && code <= 599
}

fn on_one_line(text: String) -> String {
    const BREAKS: [char; 3] = ['\r', '\n', '\0'];
    if text.contains(BREAKS) { text.replace(BREAKS, " ") } else { text }
}
