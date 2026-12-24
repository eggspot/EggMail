use std::ops::Range;

#[derive(Debug, Clone)]
pub struct Random {
    state: u64,
}

impl Random {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.state;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^ (mixed >> 31)
    }

    pub fn below(&mut self, limit: usize) -> usize {
        assert!(limit > 0, "an empty range has no random member");
        usize::try_from(self.next_u64() % limit as u64).expect("a value below a usize fits in a usize")
    }

    pub fn in_range(&mut self, range: Range<usize>) -> usize {
        range.start + self.below(range.end - range.start)
    }

    pub fn chance(&mut self, one_in: usize) -> bool {
        self.below(one_in) == 0
    }

    pub fn byte(&mut self) -> u8 {
        self.next_u64().to_le_bytes()[0]
    }

    pub fn bytes(&mut self, length: usize) -> Vec<u8> {
        (0..length).map(|_| self.byte()).collect()
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }

    pub fn text(&mut self, alphabet: &str, length: usize) -> String {
        let alphabet: Vec<char> = alphabet.chars().collect();
        (0..length).map(|_| *self.pick(&alphabet)).collect()
    }

    pub fn any_text(&mut self, max_length: usize) -> String {
        const SYNTAX: &str = " \t\r\n\0=?_\"\\()<>@,;:.-'%*aZ09";
        const BEYOND_ASCII: &str = "éßüđ世界日用한あ€–\u{2028}\u{202E}\u{85}\u{FFFD}\u{1F600}\u{10FFFF}";
        let length = self.below(max_length + 1);
        (0..length)
            .map(|_| match self.below(4) {
                0 => char::from(self.byte() & 0x7F),
                1 => self.text(SYNTAX, 1).remove(0),
                2 => self.text(BEYOND_ASCII, 1).remove(0),
                _ => char::from(b'a' + self.byte() % 26),
            })
            .collect()
    }
}
