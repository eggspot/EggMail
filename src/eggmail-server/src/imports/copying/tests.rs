use eggmail_import::MailState;

use super::*;

fn decided(messages: &[(u64, Fate)]) -> Vec<Decided> {
    let of = |(uid, (size, fate)): (u32, &(u64, Fate))| Decided {
        details: MessageDetails {
            uid,
            size: *size,
            state: MailState::default(),
            received_at: None,
            header: Bytes::new(),
        },
        fate: *fate,
    };
    (1..).zip(messages).map(of).collect()
}

#[test]
fn messages_are_downloaded_in_stretches_of_a_limited_size() {
    let (copy, skip) = (Fate::Copy, Fate::Skip);
    let messages = [(40, copy), (900, skip), (50, copy), (20, copy), (500, copy), (10, skip), (0, copy)];
    for (max_bytes, expected) in [
        (100, vec![vec![1, 2, 3], vec![4], vec![5, 6], vec![7]]),
        (0, vec![vec![1, 2], vec![3], vec![4], vec![5, 6], vec![7]]),
        (10_000, vec![vec![1, 2, 3, 4, 5, 6, 7]]),
    ] {
        let decided = decided(&messages);
        let uids = |stretch: &[Decided]| stretch.iter().map(|decided| decided.details.uid).collect::<Vec<_>>();
        let found: Vec<_> = stretches(&decided, max_bytes).into_iter().map(uids).collect();
        assert_eq!(found, expected, "{max_bytes}");
    }

    assert_eq!(stretches(&[], 100).len(), 1);
}
