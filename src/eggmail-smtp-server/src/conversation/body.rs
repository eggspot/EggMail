use eggmail_smtp_protocol::{Reply, replies};

use crate::memory::{MemoryReservation, MemoryShare};

const SMALLEST_CAPACITY: usize = 16 * 1024;

pub(super) struct Body {
    content: Vec<u8>,
    memory: MemoryReservation,
    max_size: u64,
    size: u64,
    refusal: Option<Refusal>,
}

pub(super) struct Refusal {
    pub(super) reply: Reply,
    pub(super) is_known_to_handler: bool,
}

impl Body {
    pub(super) fn new(max_size: u64, memory: &MemoryShare) -> Self {
        Self { content: Vec::new(), memory: memory.nothing_reserved(), max_size, size: 0, refusal: None }
    }

    pub(super) fn refused_by_handler(reply: Reply, memory: &MemoryShare) -> Self {
        let refusal = Refusal { reply, is_known_to_handler: true };
        Self { refusal: Some(refusal), ..Self::new(0, memory) }
    }

    pub(super) fn refusal(&self) -> Option<&Refusal> {
        self.refusal.as_ref()
    }

    pub(super) fn count(&mut self, length: u64) {
        self.size = self.size.saturating_add(length);
        if self.size > self.max_size {
            self.refuse(replies::MESSAGE_TOO_LARGE);
        }
    }

    pub(super) fn room_for(&mut self, length: usize) -> &mut Vec<u8> {
        let needed = self.content.len() + length;
        if self.refusal.is_none() && needed > self.content.capacity() {
            let capacity = needed.max(self.comfortable_capacity());
            if self.memory.grow_to(capacity as u64) {
                self.content.reserve_exact(capacity - self.content.len());
            } else {
                self.refuse(replies::INSUFFICIENT_STORAGE);
            }
        }

        if self.refusal.is_some() {
            self.content.clear();
        }

        &mut self.content
    }

    pub(super) fn append(&mut self, bytes: &[u8]) {
        self.room_for(bytes.len());
        if self.refusal.is_none() {
            self.content.extend_from_slice(bytes);
        }
    }

    pub(super) fn into_content(self) -> Result<(Vec<u8>, MemoryReservation), Refusal> {
        match self.refusal {
            Some(refusal) => Err(refusal),
            None => Ok((self.content, self.memory)),
        }
    }

    fn comfortable_capacity(&self) -> usize {
        let largest = usize::try_from(self.max_size).unwrap_or(usize::MAX);
        (2 * self.content.capacity()).min(largest).max(SMALLEST_CAPACITY)
    }

    fn refuse(&mut self, reply: Reply) {
        if self.refusal.is_none() {
            self.refusal = Some(Refusal { reply, is_known_to_handler: false });
            self.content = Vec::new();
            self.memory.release();
        }
    }
}
