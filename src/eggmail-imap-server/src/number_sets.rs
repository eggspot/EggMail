#[cfg(test)]
mod tests;

use std::fmt::Write;
use std::ops::RangeInclusive;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bound {
    Number(u32),
    Highest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumberSet(Vec<(Bound, Bound)>);

impl NumberSet {
    pub fn parse(text: &str) -> Option<Self> {
        text.split(',').map(range).collect::<Option<Vec<_>>>().map(Self)
    }

    pub(crate) fn highest_number(&self) -> Option<u32> {
        self.0.iter().flat_map(|(first, last)| [first, last]).filter_map(|bound| bound.number()).max()
    }

    pub(crate) fn ends_with_the_last_message(&self) -> bool {
        self.0.iter().all(|(first, last)| *first == Bound::Highest || *last == Bound::Highest)
    }

    pub(crate) fn resolve(&self, highest: u32) -> Vec<RangeInclusive<u32>> {
        if highest == 0 {
            return Vec::new();
        }

        let number = |bound: &Bound| bound.number().unwrap_or(highest);
        let mut pairs: Vec<(u32, u32)> = self
            .0
            .iter()
            .map(|(first, last)| (number(first), number(last)))
            .map(|(first, last)| (first.min(last), first.max(last)))
            .collect();
        pairs.sort_unstable();
        let mut ranges: Vec<RangeInclusive<u32>> = Vec::with_capacity(pairs.len());
        for (first, last) in pairs {
            match ranges.last_mut() {
                Some(previous) if first <= previous.end().saturating_add(1) => {
                    *previous = *previous.start()..=last.max(*previous.end());
                }
                _ => ranges.push(first..=last),
            }
        }

        ranges
    }
}

impl Bound {
    fn parse(text: &str) -> Option<Self> {
        if text == "*" {
            return Some(Self::Highest);
        }

        let is_number = text.bytes().all(|byte| byte.is_ascii_digit());
        text.parse().ok().filter(|number| is_number && *number > 0).map(Self::Number)
    }

    fn number(self) -> Option<u32> {
        match self {
            Self::Number(number) => Some(number),
            Self::Highest => None,
        }
    }
}

fn range(text: &str) -> Option<(Bound, Bound)> {
    let (first, last) = text.split_once(':').unwrap_or((text, text));
    Some((Bound::parse(first)?, Bound::parse(last)?))
}

pub(crate) fn contains(ranges: &[RangeInclusive<u32>], number: u32) -> bool {
    let position = ranges.partition_point(|range| *range.end() < number);
    ranges.get(position).is_some_and(|range| range.contains(&number))
}

pub(crate) fn compact(numbers: impl IntoIterator<Item = u32>) -> String {
    let mut text = String::new();
    let mut add = |first: u32, last: u32| {
        if !text.is_empty() {
            text.push(',');
        }

        let _ = if first == last { write!(text, "{first}") } else { write!(text, "{first}:{last}") };
    };
    let mut run: Option<(u32, u32)> = None;
    for number in numbers {
        run = match run {
            Some((first, last)) if last.checked_add(1) == Some(number) => Some((first, number)),
            Some((first, last)) => {
                add(first, last);
                Some((number, number))
            }
            None => Some((number, number)),
        };
    }

    if let Some((first, last)) = run {
        add(first, last);
    }

    text
}
