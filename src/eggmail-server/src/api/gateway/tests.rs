use std::collections::HashSet;

use super::{code_in, new_code};

#[test]
fn a_code_is_read_as_people_type_it() {
    for typed in ["BCDF-GHJK", "bcdf-ghjk", "bcdfghjk", " BCDF GHJK ", "B-C-D-F-G-H-J-K"] {
        assert_eq!(code_in(typed).as_deref(), Some("BCDF-GHJK"), "{typed:?}");
    }

    for other in ["", "BCDF", "BCDF-GHJ", "BCDF-GHJKL", "ACDF-GHJK", "BCDF-GHJ1", "BCDF_GHJK", "BCDFGHJ\u{212a}"] {
        assert_eq!(code_in(other), None, "{other:?}");
    }
}

#[test]
fn a_new_code_can_be_read_back_and_does_not_repeat() {
    let codes: HashSet<String> = (0..1000).map(|_| new_code()).collect();
    assert_eq!(codes.len(), 1000);
    for code in codes {
        assert_eq!(code_in(&code).as_deref(), Some(code.as_str()));
    }
}
