use crate::line_endings::{LineEndingViolation, find_special};

#[derive(Debug, Clone)]
pub struct DotStuffer {
    is_at_line_start: bool,
    is_after_cr: bool,
    is_empty: bool,
}

impl Default for DotStuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl DotStuffer {
    pub fn new() -> Self {
        Self { is_at_line_start: true, is_after_cr: false, is_empty: true }
    }

    pub fn write(&mut self, content: &[u8], output: &mut Vec<u8>) -> Result<(), LineEndingViolation> {
        self.is_empty &= content.is_empty();
        output.reserve(content.len());
        let mut rest = content;
        while let Some(first) = rest.first() {
            if self.is_after_cr {
                if *first != b'\n' {
                    return Err(LineEndingViolation::BareCr);
                }

                output.push(b'\n');
                self.is_after_cr = false;
                self.is_at_line_start = true;
                rest = &rest[1..];
                continue;
            }

            if self.is_at_line_start && *first == b'.' {
                output.push(b'.');
            }

            self.is_at_line_start = false;
            let Some(position) = find_special(rest, true) else {
                output.extend_from_slice(rest);
                return Ok(());
            };
            match rest[position] {
                b'\r' => self.is_after_cr = true,
                b'\n' => return Err(LineEndingViolation::BareLf),
                _ => return Err(LineEndingViolation::Nul),
            }

            let (line, following) = rest.split_at(position + 1);
            output.extend_from_slice(line);
            rest = following;
        }

        Ok(())
    }

    pub fn finish(&self, output: &mut Vec<u8>) -> Result<(), LineEndingViolation> {
        if self.is_after_cr {
            return Err(LineEndingViolation::BareCr);
        }

        if self.is_empty || !self.is_at_line_start {
            output.extend_from_slice(b"\r\n");
        }

        output.extend_from_slice(b".\r\n");
        Ok(())
    }
}
