#[cfg(test)]
mod tests;
mod visibility;

const LONGEST_ENTITY: usize = 10;
const LONGEST_QUOTED_TAG: usize = 2048;
const LONGEST_TARGET: usize = 2000;
const ELEMENTS_WITHOUT_CONTENT: [&str; 14] =
    ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];
const ELEMENTS_WITHOUT_READABLE_TEXT: [&str; 6] = ["script", "style", "title", "template", "svg", "textarea"];
const ELEMENTS_ON_THEIR_OWN_LINE: [&str; 31] = [
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "br",
    "caption",
    "center",
    "dd",
    "div",
    "dl",
    "dt",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "li",
    "main",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "tr",
    "ul",
];
const FIRST_LATIN_1_ENTITY: u32 = 0xa0;
const LATIN_1_ENTITIES: [&str; 96] = [
    "nbsp", "iexcl", "cent", "pound", "curren", "yen", "brvbar", "sect", "uml", "copy", "ordf", "laquo", "not", "shy",
    "reg", "macr", "deg", "plusmn", "sup2", "sup3", "acute", "micro", "para", "middot", "cedil", "sup1", "ordm",
    "raquo", "frac14", "frac12", "frac34", "iquest", "Agrave", "Aacute", "Acirc", "Atilde", "Auml", "Aring", "AElig",
    "Ccedil", "Egrave", "Eacute", "Ecirc", "Euml", "Igrave", "Iacute", "Icirc", "Iuml", "ETH", "Ntilde", "Ograve",
    "Oacute", "Ocirc", "Otilde", "Ouml", "times", "Oslash", "Ugrave", "Uacute", "Ucirc", "Uuml", "Yacute", "THORN",
    "szlig", "agrave", "aacute", "acirc", "atilde", "auml", "aring", "aelig", "ccedil", "egrave", "eacute", "ecirc",
    "euml", "igrave", "iacute", "icirc", "iuml", "eth", "ntilde", "ograve", "oacute", "ocirc", "otilde", "ouml",
    "divide", "oslash", "ugrave", "uacute", "ucirc", "uuml", "yacute", "thorn", "yuml",
];
const OTHER_ENTITIES: [(&str, char); 25] = [
    ("amp", '&'),
    ("lt", '<'),
    ("gt", '>'),
    ("quot", '"'),
    ("apos", '\''),
    ("ndash", '–'),
    ("mdash", '—'),
    ("lsquo", '‘'),
    ("rsquo", '’'),
    ("sbquo", '‚'),
    ("ldquo", '“'),
    ("rdquo", '”'),
    ("bdquo", '„'),
    ("bull", '•'),
    ("hellip", '…'),
    ("euro", '€'),
    ("trade", '™'),
    ("larr", '←'),
    ("rarr", '→'),
    ("ensp", '\u{2002}'),
    ("emsp", '\u{2003}'),
    ("thinsp", '\u{2009}'),
    ("zwnj", '\u{200c}'),
    ("zwj", '\u{200d}'),
    ("Scaron", 'Š'),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Gap {
    None,
    Space,
    Line,
}

struct TextWriter {
    text: String,
    gap: Gap,
}

impl TextWriter {
    fn widen(&mut self, gap: Gap) {
        self.gap = self.gap.max(gap);
    }

    fn push(&mut self, character: char) {
        if character.is_whitespace() {
            self.widen(Gap::Space);
            return;
        }

        if !self.text.is_empty() {
            match self.gap {
                Gap::None => {}
                Gap::Space => self.text.push(' '),
                Gap::Line => self.text.push('\n'),
            }
        }

        self.gap = Gap::None;
        self.text.push(character);
    }

    fn push_text(&mut self, encoded: &str) {
        let mut rest = encoded;
        while let Some(character) = rest.chars().next() {
            let (character, length) = match character {
                '&' => entity_at(rest).unwrap_or(('&', 1)),
                character => (character, character.len_utf8()),
            };
            self.push(character);
            rest = &rest[length..];
        }
    }

    fn push_target(&mut self, link: &OpenLink) {
        if self.text[link.text_start..].contains(&link.target) {
            return;
        }

        self.widen(Gap::Space);
        for character in ["(", link.target.as_str(), ")"].into_iter().flat_map(str::chars) {
            self.push(character);
        }
    }
}

pub fn text_of(html: &str) -> String {
    read(html, Reading::Everything)
}

pub fn shown_text_of(html: &str) -> String {
    read(html, Reading::WhatIsShown)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reading {
    Everything,
    WhatIsShown,
}

struct OpenLink {
    target: String,
    text_start: usize,
}

fn read(html: &str, reading: Reading) -> String {
    let mut link: Option<OpenLink> = None;
    let mut writer = TextWriter { text: String::with_capacity(html.len() / 4), gap: Gap::None };
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        writer.push_text(&rest[..start]);
        rest = &rest[start..];
        let Some(tag) = Tag::at(rest) else {
            writer.push('<');
            rest = &rest[1..];
            continue;
        };
        if ELEMENTS_ON_THEIR_OWN_LINE.contains(&tag.name.as_str()) {
            writer.widen(Gap::Line);
        } else if matches!(tag.name.as_str(), "td" | "th") {
            writer.widen(Gap::Space);
        }

        let (text_of_tag, after_tag) = rest.split_at(tag.length);
        rest = after_tag;
        if !tag.is_closing && ELEMENTS_WITHOUT_READABLE_TEXT.contains(&tag.name.as_str()) {
            rest = after_element(rest, &tag.name);
        }

        if reading == Reading::Everything {
            continue;
        }

        if tag.name == "a" {
            if let Some(link) = link.take() {
                writer.push_target(&link);
            }

            let target = if tag.is_closing { None } else { link_target(text_of_tag) };
            link = target.map(|target| OpenLink { target, text_start: writer.text.len() });
        }

        if !tag.is_closing && visibility::hides(text_of_tag) && !ELEMENTS_WITHOUT_CONTENT.contains(&tag.name.as_str()) {
            rest = visibility::after_hidden(rest, &tag.name);
        }
    }

    writer.push_text(rest);
    if let Some(link) = link {
        writer.push_target(&link);
    }

    writer.text
}

fn link_target(tag: &str) -> Option<String> {
    let (_, target) = attributes_of(tag).find(|(name, _)| name == "href")?;
    let target = target.trim().to_owned();
    let is_followed = ["https://", "http://", "mailto:"]
        .iter()
        .any(|scheme| target.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme)));
    (is_followed && target.len() <= LONGEST_TARGET && !target.contains(char::is_whitespace)).then_some(target)
}

fn attributes_of(tag: &str) -> impl Iterator<Item = (String, String)> {
    let mut rest = tag.trim_start_matches('<');
    rest = &rest[rest.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(rest.len())..];
    std::iter::from_fn(move || {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '/' | '>'));
        if rest.is_empty() {
            return None;
        }

        let is_after_name = |c: char| c.is_whitespace() || matches!(c, '=' | '>' | '/');
        let first = rest.chars().next().map_or(0, char::len_utf8);
        let end = rest[first..].find(is_after_name).map_or(rest.len(), |end| first + end);
        let name = rest[..end].to_ascii_lowercase();
        rest = rest[end..].trim_start();
        let Some(value) = rest.strip_prefix('=') else {
            return Some((name, String::new()));
        };
        let value = value.trim_start();
        let (value, after) = match value.chars().next() {
            Some(quote @ ('"' | '\'')) => {
                let quoted = &value[1..];
                quoted.split_once(quote).unwrap_or((quoted, ""))
            }
            _ => value.split_at(value.find(|c: char| c.is_whitespace() || c == '>').unwrap_or(value.len())),
        };
        rest = after;
        Some((name, decoded(value)))
    })
}

fn decoded(encoded: &str) -> String {
    let mut text = String::with_capacity(encoded.len());
    let mut rest = encoded;
    while let Some(character) = rest.chars().next() {
        let entity = if character == '&' { entity_at(rest) } else { None };
        let (character, length) = entity.unwrap_or((character, character.len_utf8()));
        text.push(character);
        rest = &rest[length..];
    }

    text
}

struct Tag {
    name: String,
    is_closing: bool,
    length: usize,
}

impl Tag {
    fn at(html: &str) -> Option<Self> {
        let inside = &html[1..];
        if let Some(comment) = inside.strip_prefix("!--") {
            let length = comment.find("-->").map_or(html.len(), |end| end + "<!---->".len());
            return Some(Self { name: String::new(), is_closing: false, length });
        }

        let (is_closing, name) = match inside.strip_prefix('/') {
            Some(name) => (true, name),
            None => (false, inside),
        };
        if !name.starts_with(|first: char| first.is_ascii_alphabetic() || matches!(first, '!' | '?')) {
            return None;
        }

        let end = name.find(|c: char| c.is_whitespace() || matches!(c, '>' | '/')).unwrap_or(name.len());
        Some(Self { name: name[..end].to_ascii_lowercase(), is_closing, length: tag_length(html) })
    }
}

fn tag_length(html: &str) -> usize {
    let mut quote = None;
    let mut previous = '<';
    for (position, character) in html.char_indices().take(LONGEST_QUOTED_TAG) {
        match (quote, character) {
            (None, '>') => return position + 1,
            (None, '"' | '\'') if previous == '=' => quote = Some(character),
            (Some(open), character) if open == character => quote = None,
            _ => {}
        }

        if !character.is_whitespace() {
            previous = character;
        }
    }

    html.find('>').map_or(html.len(), |end| end + 1)
}

fn after_element<'h>(html: &'h str, name: &str) -> &'h str {
    let mut rest = html;
    while let Some(start) = rest.find("</") {
        rest = &rest[start..];
        let closed = rest.as_bytes()[2..].get(..name.len());
        if closed.is_some_and(|closed| closed.eq_ignore_ascii_case(name.as_bytes())) {
            return &rest[tag_length(rest)..];
        }

        rest = &rest[2..];
    }

    ""
}

fn entity_at(text: &str) -> Option<(char, usize)> {
    let name = &text[1..];
    let end = name.bytes().take(LONGEST_ENTITY).position(|byte| byte == b';')?;
    let (name, length) = (&name[..end], end + 2);
    let character = match name.strip_prefix('#') {
        Some(number) => {
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hexadecimal) => u32::from_str_radix(hexadecimal, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code).filter(|character| *character != '\0')?
        }
        None => named_entity(name)?,
    };
    Some((character, length))
}

fn named_entity(name: &str) -> Option<char> {
    if let Some((_, character)) = OTHER_ENTITIES.iter().find(|(known, _)| *known == name) {
        return Some(*character);
    }

    let position = LATIN_1_ENTITIES.iter().position(|known| *known == name)?;
    char::from_u32(FIRST_LATIN_1_ENTITY + position as u32)
}
