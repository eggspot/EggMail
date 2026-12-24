use eggmail_storage_portability::bundle::BundleTable;
use eggmail_storage_portability::checksum::{HASH_LENGTH, HashSum, TableChecksum};

fn of_rows<'a>(rows: impl IntoIterator<Item = &'a str>) -> TableChecksum {
    let mut checksum = TableChecksum::default();
    for row in rows {
        checksum.add_row(row);
    }

    checksum
}

#[test]
fn the_order_of_the_rows_does_not_matter() {
    let forward = of_rows(["one", "two", "three"]);
    assert_eq!(forward, of_rows(["three", "one", "two"]));
    assert_eq!((forward.rows, forward.secrets), (3, None));
    for other in [of_rows(["one", "two"]), of_rows(["one", "two", "four"]), of_rows(["one", "one", "two", "three"])] {
        assert!(!forward.matches(&other), "{other:?}");
    }
}

#[test]
fn a_checksum_continues_from_the_manifest() {
    let saved = BundleTable::of("message_event", "history", &of_rows(["one", "two"]));
    let mut continued = saved.checksum().expect("the manifest is readable");
    continued.add_row("three");
    assert_eq!(continued, of_rows(["one", "two", "three"]));
}

#[test]
fn a_secret_belongs_to_its_row_its_purpose_and_the_key() {
    let digest_of = |key: &[u8], row: &str, purpose: &str, secret: &[u8]| {
        let mut checksum = TableChecksum::default();
        checksum.add_secret(key, row, purpose, secret);
        checksum.secrets.expect("a secret was added")
    };
    let first = digest_of(b"key", "row", "dkim", b"secret");
    assert_eq!(first, digest_of(b"key", "row", "dkim", b"secret"));
    for other in [
        digest_of(b"another key", "row", "dkim", b"secret"),
        digest_of(b"key", "another row", "dkim", b"secret"),
        digest_of(b"key", "row", "webhook", b"secret"),
        digest_of(b"key", "row", "dkim", b"another secret"),
    ] {
        assert_ne!(first, other);
    }
}

#[test]
fn a_sum_wraps_around_and_is_read_back() {
    let mut one = [0; HASH_LENGTH];
    one[HASH_LENGTH - 1] = 1;
    let mut sum = HashSum::default();
    sum.add(&[0xff; HASH_LENGTH]);
    assert_eq!(sum.to_hex(), "f".repeat(2 * HASH_LENGTH));
    assert_eq!(HashSum::of_hex(&sum.to_hex()), Some(sum));
    sum.add(&one);
    assert_eq!(sum, HashSum::default());
    for broken in ["", "abcd", &"g".repeat(2 * HASH_LENGTH), &"0".repeat(2 * HASH_LENGTH + 2)] {
        assert_eq!(HashSum::of_hex(broken), None, "{broken}");
    }
}
