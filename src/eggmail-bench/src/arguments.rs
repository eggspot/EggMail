use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

const OPTION: &str = "--";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidArguments(String);

impl fmt::Display for InvalidArguments {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InvalidArguments {}

impl InvalidArguments {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

#[derive(Debug, Default)]
pub struct Arguments {
    unread: BTreeMap<String, Option<String>>,
}

impl Arguments {
    pub fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Self, InvalidArguments> {
        let mut parsed = Self::default();
        let mut arguments = arguments.into_iter().peekable();
        while let Some(argument) = arguments.next() {
            let Some(name) = argument.strip_prefix(OPTION) else {
                return Err(InvalidArguments(format!("unexpected argument '{argument}'")));
            };
            let (name, value) = match name.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (name, arguments.next_if(|next| !next.starts_with(OPTION))),
            };
            if parsed.unread.insert(name.to_owned(), value).is_some() {
                return Err(InvalidArguments(format!("--{name} is given twice")));
            }
        }

        Ok(parsed)
    }

    pub fn flag(&mut self, name: &str) -> Result<bool, InvalidArguments> {
        match self.unread.remove(name) {
            None => Ok(false),
            Some(None) => Ok(true),
            Some(Some(value)) => Err(InvalidArguments(format!("--{name} takes no value, but got '{value}'"))),
        }
    }

    pub fn text(&mut self, name: &str) -> Result<Option<String>, InvalidArguments> {
        match self.unread.remove(name) {
            None => Ok(None),
            Some(Some(value)) => Ok(Some(value)),
            Some(None) => Err(InvalidArguments(format!("--{name} needs a value"))),
        }
    }

    pub fn text_or(&mut self, name: &str, default: &str) -> Result<String, InvalidArguments> {
        Ok(self.text(name)?.unwrap_or_else(|| default.to_owned()))
    }

    pub fn value<T: FromStr>(&mut self, name: &str) -> Result<Option<T>, InvalidArguments> {
        let parse = |text: String| {
            text.parse().map_err(|_| InvalidArguments(format!("--{name} cannot be '{text}'")))
        };
        self.text(name)?.map(parse).transpose()
    }

    pub fn value_or<T: FromStr>(&mut self, name: &str, default: T) -> Result<T, InvalidArguments> {
        Ok(self.value(name)?.unwrap_or(default))
    }

    pub fn finish(self) -> Result<(), InvalidArguments> {
        match self.unread.keys().next() {
            None => Ok(()),
            Some(name) => Err(InvalidArguments(format!("unknown option --{name}"))),
        }
    }
}
