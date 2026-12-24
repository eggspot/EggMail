use memchr::memchr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineError {
    TooLong,
    BareLf,
    BareCr,
}

pub const LINE_ENDING_LENGTH: usize = 2;

pub fn next_line(buffer: &[u8], max_length: usize) -> Result<Option<&[u8]>, LineError> {
    let Some(end) = memchr(b'\n', buffer) else {
        let has_bare_cr = memchr(b'\r', buffer).is_some_and(|position| position + 1 != buffer.len());
        return match (has_bare_cr, buffer.len() < max_length) {
            (true, _) => Err(LineError::BareCr),
            (false, true) => Ok(None),
            (false, false) => Err(LineError::TooLong),
        };
    };
    let Some(line) = buffer[..end].strip_suffix(b"\r") else {
        return Err(LineError::BareLf);
    };
    if end + 1 > max_length {
        return Err(LineError::TooLong);
    }

    if memchr(b'\r', line).is_some() {
        return Err(LineError::BareCr);
    }

    Ok(Some(line))
}
