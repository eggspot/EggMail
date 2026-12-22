use quick_xml::Reader;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::Event;

#[derive(Debug, Default)]
pub(crate) struct Element {
    pub(crate) name: String,
    pub(crate) text: String,
    pub(crate) children: Vec<Element>,
}

struct Part {
    name: &'static str,
    occurs: Occurs,
    content: Content,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Occurs {
    Once,
    AtMostOnce,
    AtLeastOnce,
    Any,
}

enum Content {
    Text,
    Number,
    OneOf(&'static [&'static str]),
    Sequence(&'static [Part]),
}

use Content::{Number, OneOf, Sequence, Text};
use Occurs::{Any, AtLeastOnce, AtMostOnce, Once};

const ALIGNMENTS: Content = OneOf(&["r", "s"]);
const DISPOSITIONS: Content = OneOf(&["none", "quarantine", "reject"]);
const PASS_OR_FAIL: Content = OneOf(&["pass", "fail"]);
const OVERRIDES: Content =
    OneOf(&["forwarded", "sampled_out", "trusted_forwarder", "mailing_list", "local_policy", "other"]);
const DKIM_RESULTS: Content =
    OneOf(&["none", "pass", "fail", "policy", "neutral", "temperror", "permerror"]);
const SPF_RESULTS: Content =
    OneOf(&["none", "neutral", "pass", "fail", "softfail", "temperror", "permerror"]);

const FEEDBACK: Content = Sequence(&[
    part("version", AtMostOnce, Text),
    part("report_metadata", Once, REPORT_METADATA),
    part("policy_published", Once, POLICY_PUBLISHED),
    part("record", AtLeastOnce, RECORD),
]);
const REPORT_METADATA: Content = Sequence(&[
    part("org_name", Once, Text),
    part("email", Once, Text),
    part("extra_contact_info", AtMostOnce, Text),
    part("report_id", Once, Text),
    part("date_range", Once, Sequence(&[part("begin", Once, Number), part("end", Once, Number)])),
    part("error", Any, Text),
]);
const POLICY_PUBLISHED: Content = Sequence(&[
    part("domain", Once, Text),
    part("adkim", AtMostOnce, ALIGNMENTS),
    part("aspf", AtMostOnce, ALIGNMENTS),
    part("p", Once, DISPOSITIONS),
    part("sp", Once, DISPOSITIONS),
    part("pct", Once, Number),
    part("fo", Once, Text),
]);
const RECORD: Content = Sequence(&[
    part("row", Once, ROW),
    part("identifiers", Once, IDENTIFIERS),
    part("auth_results", Once, AUTH_RESULTS),
]);
const ROW: Content = Sequence(&[
    part("source_ip", Once, Text),
    part("count", Once, Number),
    part("policy_evaluated", Once, POLICY_EVALUATED),
]);
const POLICY_EVALUATED: Content = Sequence(&[
    part("disposition", Once, DISPOSITIONS),
    part("dkim", Once, PASS_OR_FAIL),
    part("spf", Once, PASS_OR_FAIL),
    part("reason", Any, Sequence(&[part("type", Once, OVERRIDES), part("comment", AtMostOnce, Text)])),
]);
const IDENTIFIERS: Content = Sequence(&[
    part("envelope_to", AtMostOnce, Text),
    part("envelope_from", Once, Text),
    part("header_from", Once, Text),
]);
const AUTH_RESULTS: Content = Sequence(&[part("dkim", Any, DKIM_RESULT), part("spf", AtLeastOnce, SPF_RESULT)]);
const DKIM_RESULT: Content = Sequence(&[
    part("domain", Once, Text),
    part("selector", AtMostOnce, Text),
    part("result", Once, DKIM_RESULTS),
    part("human_result", AtMostOnce, Text),
]);
const SPF_RESULT: Content = Sequence(&[
    part("domain", Once, Text),
    part("scope", Once, OneOf(&["helo", "mfrom"])),
    part("result", Once, SPF_RESULTS),
]);

const fn part(name: &'static str, occurs: Occurs, content: Content) -> Part {
    Part { name, occurs, content }
}

impl Occurs {
    fn allows(self, count: usize) -> bool {
        match self {
            Once => count == 1,
            AtMostOnce => count <= 1,
            AtLeastOnce => count >= 1,
            Any => true,
        }
    }
}

impl Element {
    pub(crate) fn read(xml: &str) -> Self {
        let mut reader = Reader::from_str(xml);
        let mut open = vec![Self::default()];
        loop {
            let event = reader.read_event().expect("well-formed XML");
            let current = open.last_mut().expect("an open element");
            match event {
                Event::Start(tag) => {
                    open.push(Self { name: tag.name().as_ref().to_owned(), ..Self::default() });
                }
                Event::End(_) => {
                    let element = open.pop().expect("a started element");
                    open.last_mut().expect("a parent element").children.push(element);
                }
                Event::Text(text) => current.text.push_str(&text),
                Event::GeneralRef(reference) => match reference.resolve_char_ref().expect("a character") {
                    Some(character) => current.text.push(character),
                    None => {
                        current.text.push_str(resolve_predefined_entity(&reference).expect("a known entity"));
                    }
                },
                Event::Eof => return current.children.remove(0),
                _ => {}
            }
        }
    }

    pub(crate) fn text_at(&self, path: &str) -> &str {
        let mut element = self;
        for name in path.split('/') {
            let child = element.children.iter().find(|child| child.name == name);
            element = child.unwrap_or_else(|| panic!("no {name} of {path}"));
        }

        &element.text
    }

    fn check(&self, content: &Content) {
        let name = &self.name;
        match content {
            Text => assert!(self.children.is_empty(), "{name} has child elements"),
            Number => assert!(self.text.parse::<u64>().is_ok(), "{name} is not a number: {}", self.text),
            OneOf(keywords) => assert!(keywords.contains(&self.text.as_str()), "{name} is {}", self.text),
            Sequence(parts) => {
                let mut rest = self.children.as_slice();
                for part in *parts {
                    let count = rest.iter().take_while(|child| child.name == part.name).count();
                    assert!(part.occurs.allows(count), "{name} has {} {count} times in this place", part.name);
                    let (children, after) = rest.split_at(count);
                    children.iter().for_each(|child| child.check(&part.content));
                    rest = after;
                }

                assert!(rest.is_empty(), "{name} has the misplaced element {}", rest[0].name);
            }
        }
    }
}

pub(crate) fn assert_follows_schema(xml: &str) {
    let root = Element::read(xml);
    assert_eq!(root.name, "feedback");
    root.check(&FEEDBACK);
}
