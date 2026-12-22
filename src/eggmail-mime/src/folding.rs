use crate::error::{HeaderInjection, MimeError};

pub const PREFERRED_LINE_LENGTH: usize = 78;
pub const MAX_LINE_LENGTH: usize = 998;
pub const MAX_NAME_LENGTH: usize = 128;

pub fn validate_name(name: &str) -> Result<(), HeaderInjection> {
    let reason = if name.is_empty() {
        "empty header name"
    } else if name.len() > MAX_NAME_LENGTH {
        "header name too long"
    } else if name.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0)) {
        "header name contains CR, LF or NUL"
    } else if name.bytes().any(|b| b <= b' ' || b >= 127 || b == b':') {
        "header name contains a character that is not allowed in a field name"
    } else {
        return Ok(());
    };
    Err(HeaderInjection::new(name, reason))
}

pub fn validate_value(name: &str, value: &str, allow_non_ascii: bool) -> Result<(), HeaderInjection> {
    let problem = value.chars().find_map(|c| match c {
        '\r' | '\n' | '\0' => Some("header value contains CR, LF or NUL"),
        '\t' | ' '..='~' => None,
        _ if c.is_ascii() => Some("header value contains a control character"),
        _ if !allow_non_ascii => Some("header value contains non-ASCII characters"),
        '\u{85}' | '\u{2028}' | '\u{2029}' => Some("header value contains a Unicode line separator"),
        _ => None,
    });
    problem.map_or(Ok(()), |reason| Err(HeaderInjection::new(name, reason)))
}

pub fn fold(name: &str, value: &str, allow_non_ascii: bool) -> Result<String, MimeError> {
    let mut field = String::with_capacity(name.len() + value.len() + 16);
    append_field(&mut field, name, value, allow_non_ascii)?;
    Ok(field)
}

pub fn append_field(output: &mut String, name: &str, value: &str, allow_non_ascii: bool) -> Result<(), MimeError> {
    validate_name(name)?;
    validate_value(name, value, allow_non_ascii)?;
    let blank = [' ', '\t'];
    let mut rest = value.trim_matches(blank);
    let field_start = output.len();
    output.push_str(name);
    output.push(':');
    let mut line_start = output.len() - name.len() - 1;
    let mut column = name.len() + 1;
    let mut space = " ";
    let mut first = true;
    while !rest.is_empty() {
        let token_length = rest.find(blank).unwrap_or(rest.len());
        let token = &rest[..token_length];
        let token_columns = token.chars().count();
        if !first && column + space.len() + token_columns > PREFERRED_LINE_LENGTH {
            output.push_str("\r\n");
            line_start = output.len();
            column = 0;
        }

        output.push_str(space);
        output.push_str(token);
        column += space.len() + token_columns;
        first = false;
        if output.len() - line_start > MAX_LINE_LENGTH {
            output.truncate(field_start);
            return Err(MimeError::cannot_build(format!(
                "Header '{name}' contains a token that cannot be folded and makes a line longer than \
                 {MAX_LINE_LENGTH} bytes."
            )));
        }

        let after_token = &rest[token_length..];
        rest = after_token.trim_start_matches(blank);
        space = &after_token[..after_token.len() - rest.len()];
    }

    output.push_str("\r\n");
    Ok(())
}
