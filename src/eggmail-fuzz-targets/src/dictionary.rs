use std::fs;

use crate::corpus::fuzz_folder;

pub fn tokens(target: &str) -> Vec<Vec<u8>> {
    let path = fuzz_folder().join("dictionaries").join(format!("{target}.dict"));
    let text = fs::read_to_string(path).expect("a dictionary for every target");
    text.lines().filter(|line| !line.is_empty()).map(|line| token(line).expect("a dictionary entry")).collect()
}

fn token(line: &str) -> Option<Vec<u8>> {
    let mut rest = line.strip_prefix('"')?.strip_suffix('"')?;
    let mut token = Vec::new();
    while let Some(first) = rest.bytes().next() {
        if first != b'\\' {
            token.push(first);
            rest = rest.get(1..)?;
        } else if let Some(hexadecimal) = rest.strip_prefix("\\x") {
            token.push(u8::from_str_radix(hexadecimal.get(..2)?, 16).ok()?);
            rest = &hexadecimal[2..];
        } else {
            token.push(rest.as_bytes().get(1).copied().filter(|byte| matches!(byte, b'\\' | b'"'))?);
            rest = &rest[2..];
        }
    }

    Some(token)
}

#[cfg(test)]
mod tests {
    use super::token;

    #[test]
    fn entries_are_read_the_way_libfuzzer_reads_them() {
        assert_eq!(token(r#""b+ \x0D\x0a\"\\\xFF""#).as_deref(), Some(b"b+ \r\n\"\\\xFF".as_slice()));
        assert_eq!(token(r#""""#), Some(Vec::new()));
        for invalid in ["", "\"", "text", r#""\n""#, r#""\x4""#, r#""\xZZ""#, r#""é""#] {
            assert_eq!(token(invalid), None, "{invalid}");
        }
    }
}
