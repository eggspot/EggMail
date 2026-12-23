use std::collections::HashSet;

use super::{ALPHABET, characters_of, digest_of, generate, has_form};

#[test]
fn a_new_password_is_easy_to_type_and_is_never_the_same() {
    let mut seen = HashSet::new();
    for _ in 0..200 {
        let password = generate();
        let groups: Vec<_> = password.text.split('-').collect();
        assert_eq!(groups.iter().map(|group| group.len()).collect::<Vec<_>>(), [4; 5], "{}", password.text);
        assert!(groups.concat().bytes().all(|byte| ALPHABET.contains(&byte)), "{}", password.text);
        assert_eq!(password.digest, digest_of(&groups.concat()));
        assert!(seen.insert(password.text));
    }
}

#[test]
fn a_password_is_known_however_it_is_typed() {
    let characters = "abcdefghjkmnpqrstuvw";
    for typed in [
        "abcd-efgh-jkmn-pqrs-tuvw",
        "abcdefghjkmnpqrstuvw",
        "abcd efgh jkmn pqrs tuvw",
        " ABCD-EFGH-JKMN-PQRS-TUVW ",
    ] {
        assert_eq!(characters_of(typed).as_deref(), Some(characters), "{typed}");
    }

    let far_too_long = format!("abcd-efgh-jkmn-pqrs-tuvw{}", " ".repeat(100));
    for other in [
        "",
        "abcd-efgh-jkmn-pqrs-tuv",
        "abcd-efgh-jkmn-pqrs-tuvwx",
        "abcd-efgh-jkmn-pqrs-tuvl",
        "abcd-efgh-jkmn-pqrs-tuv0",
        "abcd_efgh_jkmn_pqrs_tuvw",
        "correct horse battery",
        "äbcd-efgh-jkmn-pqrs-tuv",
        far_too_long.as_str(),
    ] {
        assert!(!has_form(other), "{other}");
    }
}
