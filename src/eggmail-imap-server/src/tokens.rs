use bytes::Bytes;

const MAX_TAG_LENGTH: usize = 100;
const NOT_UTF8: SyntaxError = SyntaxError("The text is not valid UTF-8");
const LITERAL_EXPECTED: SyntaxError = SyntaxError("A literal is expected here");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SyntaxError(pub(crate) &'static str);

pub(crate) type Parsed<T> = Result<T, SyntaxError>;

pub(crate) fn is_atom_byte(byte: u8) -> bool {
    byte > b' ' && byte != 0x7f && !matches!(byte, b'(' | b')' | b'{' | b'%' | b'*' | b'"' | b'\\' | b']')
}

fn is_astring_byte(byte: u8) -> bool {
    is_atom_byte(byte) || byte == b']'
}

fn is_pattern_byte(byte: u8) -> bool {
    is_astring_byte(byte) || matches!(byte, b'%' | b'*')
}

pub(crate) fn is_tag_byte(byte: u8) -> bool {
    byte.is_ascii() && is_astring_byte(byte) && byte != b'+'
}

fn text_of(bytes: Bytes) -> Parsed<String> {
    String::from_utf8(bytes.into()).map_err(|_| NOT_UTF8)
}

pub(crate) struct Tokens {
    rest: Bytes,
}

impl Tokens {
    pub(crate) fn new(mut line: Bytes) -> Self {
        let without_lf = line.strip_suffix(b"\n").unwrap_or(&line);
        let length = without_lf.strip_suffix(b"\r").unwrap_or(without_lf).len();
        line.truncate(length);
        Self { rest: line }
    }

    pub(crate) fn peek(&self) -> Option<u8> {
        self.rest.first().copied()
    }

    pub(crate) fn skip(&mut self, expected: &str) -> bool {
        let start = self.rest.get(..expected.len());
        let is_next = start.is_some_and(|start| start.eq_ignore_ascii_case(expected.as_bytes()));
        if is_next {
            self.take(expected.len());
        }

        is_next
    }

    pub(crate) fn expect(&mut self, expected: &str, otherwise: &'static str) -> Parsed<()> {
        if self.skip(expected) { Ok(()) } else { Err(SyntaxError(otherwise)) }
    }

    pub(crate) fn space(&mut self) -> Parsed<()> {
        if self.take_while(|byte| byte == b' ').is_empty() {
            return Err(SyntaxError("An argument is missing"));
        }

        Ok(())
    }

    pub(crate) fn end(&mut self) -> Parsed<()> {
        self.take_while(|byte| byte == b' ');
        if self.rest.is_empty() { Ok(()) } else { Err(SyntaxError("There is unexpected text at the end")) }
    }

    pub(crate) fn skip_rest(&mut self) {
        self.rest.clear();
    }

    fn take(&mut self, length: usize) -> Bytes {
        self.rest.split_to(length)
    }

    fn take_while(&mut self, is_wanted: impl Fn(u8) -> bool) -> Bytes {
        let length = self.rest.iter().take_while(|byte| is_wanted(**byte)).count();
        self.take(length)
    }

    fn take_word(&mut self, is_wanted: impl Fn(u8) -> bool, otherwise: &'static str) -> Parsed<String> {
        let word = self.take_while(is_wanted);
        if word.is_empty() { Err(SyntaxError(otherwise)) } else { text_of(word) }
    }

    pub(crate) fn tag(&mut self) -> Parsed<String> {
        let tag = self.take_word(is_tag_byte, "The command has no tag")?;
        if tag.len() > MAX_TAG_LENGTH { Err(SyntaxError("The tag is too long")) } else { Ok(tag) }
    }

    pub(crate) fn name(&mut self) -> Parsed<String> {
        let is_name_byte = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'=');
        self.take_word(is_name_byte, "A name is expected here").map(|name| name.to_ascii_uppercase())
    }

    pub(crate) fn atom(&mut self) -> Parsed<String> {
        self.take_word(is_atom_byte, "A word is expected here")
    }

    pub(crate) fn flag(&mut self) -> Parsed<String> {
        let prefix = if self.skip("\\") { "\\" } else { "" };
        Ok(format!("{prefix}{}", self.atom()?))
    }

    pub(crate) fn astring(&mut self) -> Parsed<String> {
        match self.peek() {
            Some(b'"' | b'{') => self.string(),
            _ => self.take_word(is_astring_byte, "A text is expected here"),
        }
    }

    pub(crate) fn pattern(&mut self) -> Parsed<String> {
        match self.peek() {
            Some(b'"' | b'{') => self.string(),
            _ => self.take_word(is_pattern_byte, "A folder pattern is expected here"),
        }
    }

    fn string(&mut self) -> Parsed<String> {
        if self.peek() == Some(b'"') {
            return self.quoted();
        }

        let literal = self.literal()?;
        if literal.contains(&0) { Err(SyntaxError("NUL is not allowed here")) } else { text_of(literal) }
    }

    pub(crate) fn quoted(&mut self) -> Parsed<String> {
        const UNFINISHED: SyntaxError = SyntaxError("A quoted text is not finished");
        self.expect("\"", "A quoted text is expected here")?;
        let mut text = Vec::new();
        let mut bytes = self.rest.iter().copied().enumerate();
        while let Some((position, byte)) = bytes.next() {
            match byte {
                b'"' => {
                    self.take(position + 1);
                    return String::from_utf8(text).map_err(|_| NOT_UTF8);
                }
                b'\\' => text.push(bytes.next().ok_or(UNFINISHED)?.1),
                0 | b'\r' | b'\n' => return Err(UNFINISHED),
                _ => text.push(byte),
            }
        }

        Err(UNFINISHED)
    }

    pub(crate) fn literal(&mut self) -> Parsed<Bytes> {
        self.expect("{", LITERAL_EXPECTED.0)?;
        let size = usize::try_from(self.number64()?).map_err(|_| LITERAL_EXPECTED)?;
        self.skip("+");
        self.expect("}", LITERAL_EXPECTED.0)?;
        self.skip("\r");
        self.expect("\n", LITERAL_EXPECTED.0)?;
        if self.rest.len() < size { Err(LITERAL_EXPECTED) } else { Ok(self.take(size)) }
    }

    pub(crate) fn number64(&mut self) -> Parsed<u64> {
        const NUMBER_EXPECTED: &str = "A number is expected here";
        let digits = self.take_word(|byte| byte.is_ascii_digit(), NUMBER_EXPECTED)?;
        digits.parse().map_err(|_| SyntaxError("The number is too large"))
    }

    pub(crate) fn number_set(&mut self) -> Parsed<String> {
        let is_set_byte = |byte: u8| byte.is_ascii_digit() || matches!(byte, b'*' | b':' | b',');
        self.take_word(is_set_byte, "A set of message numbers is expected here")
    }

    pub(crate) fn list<T>(&mut self, item: impl FnMut(&mut Self) -> Parsed<T>) -> Parsed<Vec<T>> {
        self.list_up_to(usize::MAX, item)
    }

    pub(crate) fn list_up_to<T>(
        &mut self,
        max_items: usize,
        mut item: impl FnMut(&mut Self) -> Parsed<T>,
    ) -> Parsed<Vec<T>> {
        self.expect("(", "A list in parentheses is expected here")?;
        let mut items = Vec::new();
        loop {
            let is_separated = !self.take_while(|byte| byte == b' ').is_empty();
            if self.skip(")") {
                return Ok(items);
            }

            if !items.is_empty() && !is_separated {
                return Err(SyntaxError("A list is not finished"));
            }

            if items.len() == max_items {
                return Err(SyntaxError("The list is too long"));
            }

            items.push(item(self)?);
        }
    }
}
