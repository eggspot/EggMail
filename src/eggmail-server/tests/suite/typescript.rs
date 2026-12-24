use std::collections::HashMap;
use std::iter::Peekable;
use std::vec;

use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Word(String),
    Text(String),
    Mark(char),
}

#[derive(Debug, Clone)]
enum Type {
    Named { name: String, arguments: Vec<Type> },
    Literal(String),
    List(Box<Type>),
    OneOf(Vec<Type>),
    Object(Vec<Member>),
}

#[derive(Debug, Clone)]
struct Member {
    name: String,
    is_optional: bool,
    value: Type,
}

#[derive(Debug)]
struct Declaration {
    parameters: Vec<String>,
    body: Type,
}

#[derive(Debug, Default)]
pub(crate) struct Declarations(HashMap<String, Declaration>);

impl Declarations {
    pub(crate) fn parse(source: &str) -> Self {
        let mut declarations = Self::default();
        let mut reader = Reader(tokens_of(source).into_iter().peekable());
        while reader.0.next_if_eq(&Token::Word("export".to_owned())).is_some() {
            match reader.word().as_str() {
                "interface" => {
                    let (name, parameters) = reader.name_and_parameters();
                    let base = reader.0.next_if_eq(&Token::Word("extends".to_owned())).map(|_| reader.word());
                    reader.expect('{');
                    let mut members = base.map_or_else(Vec::new, |base| declarations.members_of_type(&base).to_vec());
                    members.extend(reader.members());
                    declarations.0.insert(name, Declaration { parameters, body: Type::Object(members) });
                }
                "type" if reader.0.peek() != Some(&Token::Mark('{')) => {
                    let (name, parameters) = reader.name_and_parameters();
                    reader.expect('=');
                    let body = reader.type_expression();
                    reader.expect(';');
                    declarations.0.insert(name, Declaration { parameters, body });
                }
                _ => while reader.0.next().is_some_and(|token| token != Token::Mark(';')) {},
            }
        }

        assert_eq!(reader.0.next(), None, "only exported declarations are understood");
        declarations
    }

    fn members_of_type(&self, name: &str) -> &[Member] {
        match self.0.get(name).map(|declaration| &declaration.body) {
            Some(Type::Object(members)) => members,
            other => panic!("{name} is not an interface: {other:?}"),
        }
    }

    pub(crate) fn members_of(&self, path: &str) -> Vec<&str> {
        let mut steps = path.split('.');
        let mut members = self.members_of_type(steps.next().unwrap_or_default());
        for step in steps {
            let member = members.iter().find(|member| member.name == step);
            members = self.members_in(&member.unwrap_or_else(|| panic!("no member {step} in {path}")).value);
        }

        members.iter().map(|member| member.name.as_str()).collect()
    }

    fn members_in<'a>(&'a self, value: &'a Type) -> &'a [Member] {
        match value {
            Type::Object(members) => members,
            Type::List(item) => self.members_in(item),
            Type::Named { name, .. } => self.members_of_type(name),
            other => panic!("{other:?} has no members"),
        }
    }

    pub(crate) fn mismatches(&self, expression: &str, value: &Value) -> Vec<String> {
        let expected = Reader(tokens_of(expression).into_iter().peekable()).type_expression();
        let mut problems = Vec::new();
        self.compare(&expected, value, "$", &HashMap::new(), &mut problems);
        problems
    }

    fn compare(
        &self,
        expected: &Type,
        value: &Value,
        path: &str,
        arguments: &HashMap<&str, &Type>,
        problems: &mut Vec<String>,
    ) {
        let mut expect = |is_met: bool, what: &str| {
            if !is_met {
                problems.push(format!("{path}: expected {what} but got {value}"));
            }
        };
        match expected {
            Type::Literal(text) => expect(value == text, text),
            Type::List(item) => match value.as_array() {
                None => expect(false, "a list"),
                Some(values) => {
                    for (index, value) in values.iter().enumerate() {
                        self.compare(item, value, &format!("{path}[{index}]"), arguments, problems);
                    }
                }
            },
            Type::OneOf(options) => {
                let fits = |option: &Type| {
                    let mut problems = Vec::new();
                    self.compare(option, value, path, arguments, &mut problems);
                    problems.is_empty()
                };
                expect(options.iter().any(fits), "one of the options");
            }
            Type::Object(members) => {
                if !value.is_object() {
                    return expect(false, "an object");
                }

                for member in members {
                    let path = format!("{path}.{}", member.name);
                    match value.get(&member.name) {
                        Some(value) => self.compare(&member.value, value, &path, arguments, problems),
                        None if member.is_optional => {}
                        None => problems.push(format!("{path}: missing")),
                    }
                }
            }
            Type::Named { name, arguments: given } => match (is_of_built_in_type(name, value), self.0.get(name)) {
                (Some(is_met), _) => expect(is_met, name),
                (None, Some(declaration)) => {
                    let names = declaration.parameters.iter().map(String::as_str);
                    let arguments = names.zip(given).collect();
                    self.compare(&declaration.body, value, path, &arguments, problems);
                }
                (None, None) => match arguments.get(name.as_str()) {
                    Some(argument) => self.compare(argument, value, path, &HashMap::new(), problems),
                    None => panic!("the type {name} is not declared"),
                },
            },
        }
    }
}

fn is_of_built_in_type(name: &str, value: &Value) -> Option<bool> {
    match name {
        "string" => Some(value.is_string()),
        "number" => Some(value.is_number()),
        "boolean" => Some(value.is_boolean()),
        "null" => Some(value.is_null()),
        "Record" => Some(value.is_object()),
        "unknown" => Some(true),
        _ => None,
    }
}

fn tokens_of(source: &str) -> Vec<Token> {
    let is_word = |character: char| character.is_alphanumeric() || character == '_';
    let mut tokens = Vec::new();
    let mut rest = source.trim_start();
    while let Some(first) = rest.chars().next() {
        let after = &rest[first.len_utf8()..];
        rest = if let Some(comment) = rest.strip_prefix("/*") {
            comment.split_once("*/").expect("a comment ends").1
        } else if let Some(comment) = rest.strip_prefix("//") {
            comment.split_once('\n').map_or("", |(_, after)| after)
        } else if first == '\'' {
            let (text, after) = after.split_once('\'').expect("a literal ends");
            tokens.push(Token::Text(text.to_owned()));
            after
        } else if is_word(first) {
            let (word, after) = rest.split_at(rest.find(|character| !is_word(character)).unwrap_or(rest.len()));
            tokens.push(Token::Word(word.to_owned()));
            after
        } else {
            tokens.push(Token::Mark(first));
            after
        };
        rest = rest.trim_start();
    }

    tokens
}

struct Reader(Peekable<vec::IntoIter<Token>>);

impl Reader {
    fn takes(&mut self, mark: char) -> bool {
        self.0.next_if_eq(&Token::Mark(mark)).is_some()
    }

    #[track_caller]
    fn expect(&mut self, mark: char) {
        assert_eq!(self.0.next(), Some(Token::Mark(mark)));
    }

    #[track_caller]
    fn word(&mut self) -> String {
        match self.0.next() {
            Some(Token::Word(word)) => word,
            other => panic!("a word is expected, not {other:?}"),
        }
    }

    fn name_and_parameters(&mut self) -> (String, Vec<String>) {
        let name = self.word();
        let mut parameters = Vec::new();
        if self.takes('<') {
            while !self.takes('>') {
                parameters.push(self.word());
                self.takes(',');
            }
        }

        (name, parameters)
    }

    fn type_expression(&mut self) -> Type {
        self.takes('|');
        let first = self.single_type();
        let mut options = vec![first];
        while self.takes('|') {
            options.push(self.single_type());
        }

        if options.len() == 1 { options.remove(0) } else { Type::OneOf(options) }
    }

    fn single_type(&mut self) -> Type {
        let mut found = match self.0.next() {
            Some(Token::Text(text)) => Type::Literal(text),
            Some(Token::Mark('{')) => Type::Object(self.members()),
            Some(Token::Word(name)) => Type::Named { name, arguments: self.type_arguments() },
            other => panic!("a type is expected, not {other:?}"),
        };
        while self.takes('[') {
            self.expect(']');
            found = Type::List(Box::new(found));
        }

        found
    }

    fn type_arguments(&mut self) -> Vec<Type> {
        let mut arguments = Vec::new();
        if self.takes('<') {
            while !self.takes('>') {
                arguments.push(self.type_expression());
                self.takes(',');
            }
        }

        arguments
    }

    fn members(&mut self) -> Vec<Member> {
        let mut members = Vec::new();
        while !self.takes('}') {
            if self.takes('[') {
                self.index_signature();
            } else {
                let (name, is_optional) = (self.word(), self.takes('?'));
                self.expect(':');
                members.push(Member { name, is_optional, value: self.type_expression() });
            }

            let _ = self.takes(';') || self.takes(',');
        }

        members
    }

    fn index_signature(&mut self) {
        while self.0.next().is_some_and(|token| token != Token::Mark(']')) {}
        self.expect(':');
        self.type_expression();
    }
}

mod tests {
    use serde_json::json;

    use super::Declarations;

    const SOURCE: &str = "
        // A line comment with 'quotes'.
        export type Level = 'low' | 'high';
        /* A block { comment }. */
        export interface Base { id: string; [extra: string]: unknown }
        export interface Note<T> extends Base {
          level: Level;
          size?: number | null;
          tags: Record<string, string>;
          items: { name: T; done: boolean }[];
        }
        export const LEVELS = ['low', 'high'] as const;
        export type { Problem } from './problem';
        export interface Last { note: Note<string> }
    ";

    fn note() -> serde_json::Value {
        json!({ "id": "1", "level": "low", "tags": {}, "items": [{ "name": "a", "done": true }], "new": 1 })
    }

    #[test]
    fn a_value_of_the_declared_type_has_no_mismatches() {
        let declarations = Declarations::parse(SOURCE);
        assert!(declarations.mismatches("Note<string>", &note()).is_empty());
        assert!(declarations.mismatches("Note<string>[]", &json!([note(), note()])).is_empty());
        assert!(declarations.mismatches("Last", &json!({ "note": note() })).is_empty());
        assert_eq!(declarations.members_of("Note"), ["id", "level", "size", "tags", "items"]);
        assert_eq!(declarations.members_of("Last.note.items"), ["name", "done"]);
    }

    #[test]
    fn every_mismatch_names_its_place() {
        let declarations = Declarations::parse(SOURCE);
        let cases = [
            ("id", json!(null), "$.id: expected string but got null"),
            ("level", json!("middle"), "$.level: expected one of the options but got \"middle\""),
            ("size", json!("1"), "$.size: expected one of the options but got \"1\""),
            ("tags", json!([]), "$.tags: expected Record but got []"),
            ("items", json!({}), "$.items: expected a list but got {}"),
            ("items", json!([{ "name": 1, "done": true }]), "$.items[0].name: expected string but got 1"),
            ("items", json!([{ "name": "a" }]), "$.items[0].done: missing"),
        ];
        for (member, value, problem) in cases {
            let mut changed = note();
            changed[member] = value;
            assert_eq!(declarations.mismatches("Note<string>", &changed), [problem]);
        }

        assert_eq!(declarations.mismatches("Last", &json!([])), ["$: expected an object but got []"]);
    }
}
