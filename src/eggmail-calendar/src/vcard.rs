use std::collections::HashSet;

use crate::CalendarError;
use crate::component::Component;
use crate::content_line::ContentLine;
use crate::text;

const MOST_ENTRIES: usize = 100;
const KNOWN_KINDS: [&str; 6] = ["home", "work", "cell", "fax", "main", "other"];

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CardEntry {
    pub value: String,
    pub kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Card {
    pub uid: String,
    pub full_name: String,
    pub given_name: Option<String>,
    pub family_name: Option<String>,
    pub nickname: Option<String>,
    pub organization: Option<String>,
    pub title: Option<String>,
    pub emails: Vec<CardEntry>,
    pub phones: Vec<CardEntry>,
    pub addresses: Vec<CardEntry>,
    pub birthday: Option<String>,
    pub url: Option<String>,
    pub note: Option<String>,
}

impl Card {
    pub fn parse(input: &str) -> Result<(Self, Component), CalendarError> {
        let component = Component::parse(input, "VCARD")?;
        Ok((Self::of_component(&component)?, component))
    }

    pub fn of_component(component: &Component) -> Result<Self, CalendarError> {
        if component.name != "VCARD" {
            return Err(CalendarError::Empty);
        }

        let name: Vec<String> = component.first("N").map(|line| text::split(&line.value, ';')).unwrap_or_default();
        let part = |index: usize| name.get(index).map(|part| part.trim().to_owned()).filter(|part| !part.is_empty());
        let (family_name, given_name) = (part(0), part(1));
        let emails = entries_of(component, "EMAIL", |value| text::unescape(value));
        let organization = component.first("ORG").map(|line| {
            let parts = text::split(&line.value, ';').into_iter().filter(|part| !part.trim().is_empty());
            parts.collect::<Vec<_>>().join(", ")
        });
        let organization = organization.filter(|organization| !organization.is_empty());
        let written_name = [given_name.as_deref(), family_name.as_deref()].into_iter().flatten().collect::<Vec<_>>();
        let full_name = component
            .text_of("FN")
            .or_else(|| Some(written_name.join(" ")).filter(|name| !name.is_empty()))
            .or_else(|| organization.clone())
            .or_else(|| emails.first().map(|email: &CardEntry| email.value.clone()))
            .unwrap_or_default();
        Ok(Self {
            uid: component.text_of("UID").unwrap_or_default(),
            full_name: full_name.trim().to_owned(),
            given_name,
            family_name,
            nickname: component.text_of("NICKNAME"),
            organization,
            title: component.text_of("TITLE"),
            emails,
            phones: entries_of(component, "TEL", |value| {
                let value = text::unescape(value);
                value.strip_prefix("tel:").map(str::to_owned).unwrap_or(value)
            }),
            addresses: entries_of(component, "ADR", |value| {
                let parts = text::split(value, ';').into_iter().filter(|part| !part.trim().is_empty());
                parts.collect::<Vec<_>>().join("\n")
            }),
            birthday: component.first("BDAY").and_then(|line| written_birthday(&line.value)),
            url: component.first("URL").map(|line| text::unescape(&line.value)).filter(|url| !url.is_empty()),
            note: component.text_of("NOTE"),
        })
    }

    pub fn to_component(&self) -> Component {
        let mut component = Component::new("VCARD");
        component.lines.push(ContentLine::new("VERSION", "3.0"));
        component.lines.push(ContentLine::new("PRODID", "-//EggMail//EggMail//EN"));
        self.write_to(&mut component);
        component
    }

    pub fn write_to(&self, component: &mut Component) {
        component.set_text("UID", Some(&self.uid));
        component.set_text("FN", Some(&self.full_name));
        let old: Vec<String> = component.first("N").map(|line| text::split(&line.value, ';')).unwrap_or_default();
        let kept = |index: usize| old.get(index).map(|part| text::escape(part)).unwrap_or_default();
        let part = |value: &Option<String>| value.as_deref().map(text::escape).unwrap_or_default();
        let (family, given) = (part(&self.family_name), part(&self.given_name));
        component.set(ContentLine::new("N", format!("{family};{given};{};{};{}", kept(2), kept(3), kept(4))));
        component.set_text("NICKNAME", self.nickname.as_deref());
        let known = Self::of_component(component).unwrap_or_default();
        if known.organization != self.organization {
            component.set_text("ORG", self.organization.as_deref());
        }

        component.set_text("TITLE", self.title.as_deref());
        component.set_text("NOTE", self.note.as_deref());
        component.remove("URL");
        component.lines.extend(self.url.as_ref().map(|url| ContentLine::new("URL", text::escape(url))));
        if known.birthday != self.birthday {
            component.remove("BDAY");
            component.lines.extend(self.birthday.as_ref().map(|day| ContentLine::new("BDAY", day.as_str())));
        }

        replace_entries(component, "EMAIL", &known.emails, &self.emails, |value| text::escape(value));
        replace_entries(component, "TEL", &known.phones, &self.phones, |value| text::escape(value));
        replace_entries(component, "ADR", &known.addresses, &self.addresses, |value| {
            let mut lines: Vec<&str> = value.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
            let street = if lines.is_empty() { "" } else { lines.remove(0) };
            format!(";;{};{};;;", text::escape(street), text::escape(&lines.join(", ")))
        });
    }

    pub fn search_text(&self) -> String {
        let entries = self.emails.iter().chain(&self.phones).map(|entry| entry.value.as_str());
        let texts = [&self.nickname, &self.organization].into_iter().flatten().map(String::as_str);
        std::iter::once(self.full_name.as_str())
            .chain(entries)
            .chain(texts)
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    }
}

fn entries_of(component: &Component, name: &str, read: impl Fn(&str) -> String) -> Vec<CardEntry> {
    let entries = component
        .all(name)
        .take(MOST_ENTRIES)
        .map(|line| CardEntry { value: read(&line.value).trim().to_owned(), kind: kind_of(component, line) });
    entries.filter(|entry| !entry.value.is_empty()).collect()
}

fn kind_of(component: &Component, line: &ContentLine) -> Option<String> {
    let types: Vec<String> =
        line.values_of("TYPE").flat_map(|value| value.split(',')).map(|value| value.trim().to_lowercase()).collect();
    let known = KNOWN_KINDS.iter().find(|kind| types.iter().any(|value| value == *kind)).map(|kind| (*kind).to_owned());
    known.or_else(|| {
        let group = line.group.as_deref()?;
        let label = component.all("X-ABLABEL").find(|label| label.group.as_deref() == Some(group))?;
        Some(label.value.trim_start_matches("_$!<").trim_end_matches(">!$_").to_lowercase())
    })
}

fn replace_entries(
    component: &mut Component,
    name: &str,
    before: &[CardEntry],
    after: &[CardEntry],
    write: impl Fn(&str) -> String,
) {
    if before == after {
        return;
    }

    let groups: HashSet<String> = component.all(name).filter_map(|line| line.group.clone()).collect();
    component.remove(name);
    let is_label_of_these = |line: &ContentLine| {
        line.name.starts_with("X-AB") && line.group.as_ref().is_some_and(|group| groups.contains(group))
    };
    component.lines.retain(|line| !is_label_of_these(line));
    for entry in after {
        let mut line = ContentLine::new(name, write(&entry.value));
        let kind = entry.kind.as_deref().filter(|kind| KNOWN_KINDS.contains(kind) && *kind != "other");
        line.set_parameter("TYPE", kind.map(str::to_uppercase).as_deref());
        component.lines.push(line);
    }
}

fn written_birthday(value: &str) -> Option<String> {
    let day = value.split(['T', 't']).next()?.trim();
    let digits: String = day.chars().filter(char::is_ascii_digit).collect();
    match (day.starts_with("--"), digits.len()) {
        (false, 8) => Some(format!("{}-{}-{}", &digits[..4], &digits[4..6], &digits[6..])),
        (true, 4) => Some(format!("--{}-{}", &digits[..2], &digits[2..])),
        _ => None,
    }
}
