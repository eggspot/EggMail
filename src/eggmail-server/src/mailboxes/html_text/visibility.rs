use super::{Tag, attributes_of};

const ELEMENTS_ENDED_BY_THE_NEXT: [&str; 9] = ["dd", "dt", "li", "option", "p", "td", "th", "tr", "tbody"];
const ELEMENTS_THAT_HOLD_THEM: [&str; 10] =
    ["body", "div", "dl", "ol", "select", "table", "tbody", "thead", "tr", "ul"];
const SMALLEST_READABLE_PIXELS: f64 = 2.0;
const SMALLEST_READABLE_SHARE: f64 = 0.15;
const SMALLEST_OPACITY: f64 = 0.05;
const OFF_THE_PAGE: f64 = -900.0;

struct Style {
    declarations: Vec<(String, String)>,
}

impl Style {
    fn parse(style: &str) -> Self {
        let declarations = style.split(';').filter_map(|declaration| {
            let (name, value) = declaration.split_once(':')?;
            let value: String = value.to_ascii_lowercase().split_whitespace().collect();
            let value = value.strip_suffix("!important").map(str::to_owned).unwrap_or(value);
            Some((name.trim().to_ascii_lowercase(), value))
        });
        Self { declarations: declarations.collect() }
    }

    fn value(&self, name: &str) -> Option<&str> {
        self.declarations.iter().rev().find(|(known, _)| known == name).map(|(_, value)| value.as_str())
    }

    fn is(&self, name: &str, values: &[&str]) -> bool {
        self.value(name).is_some_and(|value| values.contains(&value))
    }

    fn pixels(&self, name: &str) -> Option<f64> {
        measure(self.value(name)?).map(|(number, _)| number)
    }

    fn hides(&self) -> bool {
        self.is("display", &["none"])
            || self.is("visibility", &["hidden", "collapse"])
            || self.value("opacity").and_then(measure).is_some_and(|(opacity, _)| opacity < SMALLEST_OPACITY)
            || self.value("font-size").and_then(measure).is_some_and(is_unreadable)
            || self.is_without_room()
            || self.is_off_the_page()
            || self.has_color_of_background()
    }

    fn is_without_room(&self) -> bool {
        let is_nothing = |name| self.pixels(name).is_some_and(|size| size < SMALLEST_READABLE_PIXELS);
        self.is("overflow", &["hidden", "clip"])
            && ["height", "max-height", "width", "max-width"].into_iter().any(is_nothing)
    }

    fn is_off_the_page(&self) -> bool {
        let is_far_away = |name| self.pixels(name).is_some_and(|place| place < OFF_THE_PAGE);
        ["left", "top", "right", "text-indent", "margin-left", "margin-top"].into_iter().any(is_far_away)
    }

    fn has_color_of_background(&self) -> bool {
        let background = self.value("background-color").or_else(|| self.value("background"));
        self.is("color", &["transparent"]) || (background.is_some() && self.value("color") == background)
    }
}

fn measure(value: &str) -> Option<(f64, &str)> {
    let is_number = |c: char| c.is_ascii_digit() || matches!(c, '.' | '-' | '+');
    let end = value.find(|c: char| !is_number(c)).unwrap_or(value.len());
    Some((value[..end].parse().ok()?, &value[end..]))
}

fn is_unreadable((size, unit): (f64, &str)) -> bool {
    match unit {
        "em" | "rem" => size < SMALLEST_READABLE_SHARE,
        "%" => size < SMALLEST_READABLE_SHARE * 100.0,
        _ => size < SMALLEST_READABLE_PIXELS,
    }
}

pub(super) fn hides(tag: &str) -> bool {
    attributes_of(tag).any(|(name, value)| match name.as_str() {
        "hidden" => true,
        "style" => Style::parse(&value).hides(),
        _ => false,
    })
}

pub(super) fn after_hidden<'h>(html: &'h str, name: &str) -> &'h str {
    let ends_at_next = ELEMENTS_ENDED_BY_THE_NEXT.contains(&name);
    let (mut depth, mut inner_holders) = (1, 0);
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        let Some(tag) = Tag::at(rest) else {
            rest = &rest[1..];
            continue;
        };
        if tag.name == name {
            if !tag.is_closing && ends_at_next {
                return rest;
            }

            depth = if tag.is_closing { depth - 1 } else { depth + 1 };
        } else if ends_at_next && ELEMENTS_THAT_HOLD_THEM.contains(&tag.name.as_str()) {
            if tag.is_closing && inner_holders == 0 {
                return rest;
            }

            inner_holders = if tag.is_closing { inner_holders - 1 } else { inner_holders + 1 };
        }

        rest = &rest[tag.length..];
        if depth == 0 {
            return rest;
        }
    }

    ""
}
