use crate::line_endings::{LineEndingViolation, find_special};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataProgress {
    NeedsMore,
    Complete { consumed: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    LineStart,
    InLine,
    AfterCr,
    AfterDot,
    AfterDotCr,
}

#[derive(Debug, Clone)]
pub struct DataScanner {
    rejects_nul: bool,
    state: State,
    bytes_written: u64,
}

impl DataScanner {
    pub fn new(rejects_nul: bool) -> Self {
        Self { rejects_nul, state: State::LineStart, bytes_written: 0 }
    }

    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    pub fn scan(&mut self, input: &[u8], output: &mut Vec<u8>) -> Result<DataProgress, LineEndingViolation> {
        let mut position = 0;
        let mut kept_from = 0;
        while let Some(&byte) = input.get(position) {
            match self.state {
                State::LineStart if byte == b'.' => {
                    self.keep(&input[kept_from..position], output);
                    position += 1;
                    kept_from = position;
                    self.state = State::AfterDot;
                }
                State::LineStart => self.state = State::InLine,
                State::InLine => {
                    let Some(found) = find_special(&input[position..], self.rejects_nul) else {
                        break;
                    };
                    position += found;
                    match input[position] {
                        b'\r' => self.state = State::AfterCr,
                        b'\n' => return Err(LineEndingViolation::BareLf),
                        _ => return Err(LineEndingViolation::Nul),
                    }

                    position += 1;
                }
                State::AfterCr if byte == b'\n' => {
                    position += 1;
                    self.state = State::LineStart;
                }
                State::AfterDot if byte == b'\r' => {
                    position += 1;
                    kept_from = position;
                    self.state = State::AfterDotCr;
                }
                State::AfterDot => self.state = State::InLine,
                State::AfterDotCr if byte == b'\n' => {
                    self.state = State::LineStart;
                    return Ok(DataProgress::Complete { consumed: position + 1 });
                }
                State::AfterCr | State::AfterDotCr => return Err(LineEndingViolation::BareCr),
            }
        }

        self.keep(&input[kept_from..], output);
        Ok(DataProgress::NeedsMore)
    }

    fn keep(&mut self, bytes: &[u8], output: &mut Vec<u8>) {
        output.extend_from_slice(bytes);
        self.bytes_written += bytes.len() as u64;
    }
}
