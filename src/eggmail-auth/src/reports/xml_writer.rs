const INDENT: &str = "  ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XmlLayout {
    Indented,
    Compact,
}

pub(super) struct XmlWriter {
    text: String,
    depth: usize,
    layout: XmlLayout,
}

impl XmlWriter {
    pub(super) fn starting_document(layout: XmlLayout) -> Self {
        Self { text: r#"<?xml version="1.0" encoding="utf-8"?>"#.to_owned(), depth: 0, layout }
    }

    pub(super) fn parent(&mut self, name: &str, write_children: impl FnOnce(&mut Self)) {
        self.start_line();
        self.text.push_str(&format!("<{name}>"));
        self.depth += 1;
        write_children(self);
        self.depth -= 1;
        self.start_line();
        self.text.push_str(&format!("</{name}>"));
    }

    pub(super) fn element(&mut self, name: &str, value: &str) {
        self.start_line();
        self.text.push_str(&format!("<{name}>"));
        self.text.extend(value.chars().map(legal_character).map(escaped));
        self.text.push_str(&format!("</{name}>"));
    }

    pub(super) fn optional_element(&mut self, name: &str, value: Option<&str>) {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            self.element(name, value);
        }
    }

    pub(super) fn finish(self) -> String {
        self.text
    }

    fn start_line(&mut self) {
        if self.layout == XmlLayout::Indented {
            self.text.push('\n');
            self.text.extend(std::iter::repeat_n(INDENT, self.depth));
        }
    }
}

fn legal_character(c: char) -> char {
    let is_legal = matches!(c, '\t' | '\n' | '\r' | ' '..='\u{FFFD}' | '\u{10000}'..);
    if is_legal { c } else { '?' }
}

fn escaped(c: char) -> String {
    match c {
        '&' => "&amp;".to_owned(),
        '<' => "&lt;".to_owned(),
        '>' => "&gt;".to_owned(),
        '\r' => "&#13;".to_owned(),
        _ => c.to_string(),
    }
}
