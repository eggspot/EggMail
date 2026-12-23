use super::{NumberSet, compact, contains};

type Ranges = &'static [(u32, u32)];

#[test]
fn sets_are_resolved_against_the_highest_number() {
    let cases: [(&str, u32, Ranges); 9] = [
        ("1", 5, &[(1, 1)]),
        ("*", 5, &[(5, 5)]),
        ("2:4,1", 5, &[(1, 4)]),
        ("4:2", 5, &[(2, 4)]),
        ("9:*", 5, &[(5, 9)]),
        ("*:3", 5, &[(3, 5)]),
        ("1,3,5:7,6:9", 20, &[(1, 1), (3, 3), (5, 9)]),
        ("1:*", 0, &[]),
        ("4294967295,1:4294967295", 7, &[(1, u32::MAX)]),
    ];
    for (text, highest, expected) in cases {
        let ranges = NumberSet::parse(text).expect(text).resolve(highest);
        let pairs: Vec<(u32, u32)> = ranges.iter().map(|range| (*range.start(), *range.end())).collect();
        assert_eq!(pairs, expected, "{text}");
    }
}

#[test]
fn broken_sets_are_refused() {
    for text in ["", "0", "1,", ",1", "1:", ":2", "1:2:3", "a", "+1", "-1", "4294967296", "1 2", "**"] {
        assert_eq!(NumberSet::parse(text), None, "{text}");
    }
}

#[test]
fn a_number_is_found_in_ranges() {
    let ranges = [2..=4, 8..=8];
    let found: Vec<u32> = (0..10).filter(|number| contains(&ranges, *number)).collect();
    assert_eq!(found, [2, 3, 4, 8]);
}

#[test]
fn numbers_are_written_as_short_as_possible_and_keep_their_order() {
    let cases: [(&[u32], &str); 5] =
        [(&[], ""), (&[7], "7"), (&[1, 2, 3, 5], "1:3,5"), (&[9, 4, 5], "9,4:5"), (&[u32::MAX, 1], "4294967295,1")];
    for (numbers, expected) in cases {
        assert_eq!(compact(numbers.iter().copied()), expected);
    }
}
