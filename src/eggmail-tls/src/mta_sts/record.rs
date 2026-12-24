const MAX_RECORD_LENGTH: usize = 1024;
const MAX_ID_LENGTH: usize = 32;
const VERSION: &str = "STSv1";

pub fn parse_id(record: &str) -> Option<String> {
    if record.len() > MAX_RECORD_LENGTH {
        return None;
    }

    let mut fields = crate::reporting::tag_list(record);
    let (name, version) = fields.next()??;
    if !name.eq_ignore_ascii_case("v") || version != VERSION {
        return None;
    }

    let mut id = None;
    for field in fields {
        let (name, value) = field?;
        if name.eq_ignore_ascii_case("id") {
            if id.is_some() || !is_valid_id(value) {
                return None;
            }

            id = Some(value.to_owned());
        }
    }

    id
}

pub fn select_id<'a>(records: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let mut candidates =
        records.into_iter().filter(|record| record.trim_start_matches([' ', '\t']).starts_with("v=STSv1"));
    let only = candidates.next()?;
    if candidates.next().is_some() { None } else { parse_id(only) }
}

fn is_valid_id(id: &str) -> bool {
    (1..=MAX_ID_LENGTH).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}
