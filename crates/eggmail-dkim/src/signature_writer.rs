const MAX_LINE_LENGTH: usize = 78;
const FOLD: &str = "\r\n\t";
const SMALLEST_VALUE_PIECE: usize = 4;

pub struct SignatureWriter {
    text: String,
    line_start: usize,
}

impl SignatureWriter {
    pub fn starting_with(name: &str) -> Self {
        let mut text = String::with_capacity(1024);
        text.push_str(name);
        text.push(':');
        Self { text, line_start: 0 }
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.text.as_bytes()
    }

    pub fn finish(mut self) -> Vec<u8> {
        self.text.push_str("\r\n");
        self.text.into_bytes()
    }

    pub fn token(&mut self, token: &str) {
        self.token_with_room_after(token, 0);
    }

    pub fn token_with_room_after(&mut self, token: &str, room: usize) {
        if self.column() + 1 + token.len() + room > MAX_LINE_LENGTH {
            self.fold();
        } else {
            self.text.push(' ');
        }

        self.text.push_str(token);
    }

    pub fn unbroken(&mut self, piece: &str) {
        if self.column() + piece.len() > MAX_LINE_LENGTH && self.column() > 1 {
            self.fold();
        }

        self.text.push_str(piece);
    }

    pub fn base64(&mut self, value: &str) {
        let mut rest = value;
        while !rest.is_empty() {
            let room = MAX_LINE_LENGTH.saturating_sub(self.column());
            if room < SMALLEST_VALUE_PIECE && rest.len() > room {
                self.fold();
                continue;
            }

            let (piece, after) = rest.split_at(rest.len().min(room));
            self.text.push_str(piece);
            rest = after;
            if !rest.is_empty() {
                self.fold();
            }
        }
    }

    pub fn end_tag(&mut self) {
        self.text.push(';');
    }

    fn column(&self) -> usize {
        self.text.len() - self.line_start
    }

    fn fold(&mut self) {
        self.text.push_str(FOLD);
        self.line_start = self.text.len() - 1;
    }
}
