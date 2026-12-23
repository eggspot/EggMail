use eggmail_testkit::Random;

const MAX_STEPS: usize = 6;
const MUTATION_KINDS: usize = 14;
const MAX_REWRITTEN_LINE_ENDINGS: usize = 4;
const TELLING_BYTES: &[u8] = b"\x00\x01\x07\t\n\r\x1F \"(),./:;<=>@\\\x7F\x80\xBF\xC0\xC1\xE0\xF0\xFE\xFF";

pub struct Mutator {
    random: Random,
    seeds: Vec<Vec<u8>>,
    tokens: Vec<Vec<u8>>,
    max_length: usize,
}

impl Mutator {
    pub fn new(seed: u64, seeds: Vec<Vec<u8>>, tokens: Vec<Vec<u8>>, max_length: usize) -> Self {
        assert!(!seeds.is_empty() && !tokens.is_empty(), "mutations start from seeds and tokens");
        Self { random: Random::new(seed), seeds, tokens, max_length }
    }

    pub fn next_input(&mut self) -> Vec<u8> {
        let mut data = self.random.pick(&self.seeds).clone();
        for _ in 0..self.random.in_range(1..MAX_STEPS + 1) {
            self.mutate(&mut data);
            data.truncate(self.max_length);
        }

        data
    }

    fn mutate(&mut self, data: &mut Vec<u8>) {
        let kind = self.random.below(MUTATION_KINDS);
        if data.is_empty() && !matches!(kind, 3 | 7..=9) {
            data.push(self.random.byte());
            return;
        }

        match kind {
            0 => {
                let bit = 1 << self.random.below(8);
                let at = self.random.below(data.len());
                data[at] ^= bit;
            }
            1 => {
                let at = self.random.below(data.len());
                data[at] = self.random.byte();
            }
            2 => {
                let at = self.random.below(data.len());
                data[at] = *self.random.pick(TELLING_BYTES);
            }
            3 => {
                let at = self.random.below(data.len() + 1);
                data.insert(at, *self.random.pick(TELLING_BYTES));
            }
            4 => {
                let removed = self.stretch(data.len(), 16);
                data.drain(removed);
            }
            5 => {
                let copy = data[self.stretch(data.len(), 64)].to_vec();
                self.insert_somewhere(data, &copy);
            }
            6 => self.repeat_a_stretch(data),
            7 => {
                let other = self.random.pick(&self.seeds).clone();
                if !other.is_empty() {
                    let piece = self.stretch(other.len(), 128);
                    self.insert_somewhere(data, &other[piece]);
                }
            }
            8 | 9 => {
                let token = self.random.pick(&self.tokens).clone();
                self.insert_somewhere(data, &token);
            }
            10 => {
                let replaced = self.stretch(data.len(), 8);
                data.splice(replaced, self.random.pick(&self.tokens).iter().copied());
            }
            11 => self.rewrite_line_endings(data),
            12 => data.truncate(self.random.below(data.len())),
            _ => {
                let start = self.random.below(data.len());
                data.drain(..start);
            }
        }
    }

    fn stretch(&mut self, length: usize, longest: usize) -> std::ops::Range<usize> {
        let start = self.random.below(length);
        start..length.min(start + self.random.in_range(1..longest + 1))
    }

    fn insert_somewhere(&mut self, data: &mut Vec<u8>, piece: &[u8]) {
        let at = self.random.below(data.len() + 1);
        data.splice(at..at, piece.iter().copied());
    }

    fn repeat_a_stretch(&mut self, data: &mut Vec<u8>) {
        let repeated = self.stretch(data.len(), 24);
        let most_copies = if self.random.chance(8) { 4000 } else { 60 };
        let copies = 2 + self.random.below(most_copies);
        let start = repeated.start;
        let piece = data[repeated].repeat(copies);
        data.splice(start..start, piece.into_iter().take(self.max_length));
    }

    fn rewrite_line_endings(&mut self, data: &mut Vec<u8>) {
        let replacement = *self.random.pick(&[b"\n".as_slice(), b"\r", b"\r\r\n", b"\r\n "]);
        let mut rewritten = 0;
        let mut at = 0;
        while at + 1 < data.len() && rewritten < MAX_REWRITTEN_LINE_ENDINGS {
            if data[at..].starts_with(b"\r\n") && self.random.chance(3) {
                data.splice(at..at + 2, replacement.iter().copied());
                at += replacement.len();
                rewritten += 1;
            } else {
                at += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Mutator;

    fn inputs(seed: u64) -> Vec<Vec<u8>> {
        let seeds = vec![b"MAIL FROM:<a@example.com>\r\nDATA\r\n".to_vec(), Vec::new()];
        let mut mutator = Mutator::new(seed, seeds, vec![b"BDAT ".to_vec()], 100);
        (0..2000).map(|_| mutator.next_input()).collect()
    }

    #[test]
    fn the_same_seed_gives_the_same_inputs() {
        assert_eq!(inputs(1), inputs(1));
        assert_ne!(inputs(1), inputs(2));
    }

    #[test]
    fn inputs_are_different_and_never_too_long() {
        let mut inputs = inputs(1);

        assert!(inputs.iter().all(|input| input.len() <= 100));
        assert!(inputs.iter().any(|input| input.windows(5).any(|window| window == b"BDAT ")));
        inputs.sort();
        inputs.dedup();
        assert!(inputs.len() > 1000, "{} different inputs", inputs.len());
    }
}
