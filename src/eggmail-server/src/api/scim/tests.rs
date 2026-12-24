use super::parse_filter;

#[test]
fn the_filters_of_identity_services_are_understood() {
    for (filter, attribute, value) in [
        (r#"userName eq "An@acme.test""#, "username", "An@acme.test"),
        (r#"externalId EQ "0x\"1""#, "externalid", "0x\"1"),
        (r#"displayName eq "Sales team""#, "displayname", "Sales team"),
    ] {
        assert_eq!(parse_filter(filter), Some((attribute.to_owned(), value.to_owned())), "{filter}");
    }

    for filter in ["", "userName", "userName co \"a\"", "userName eq a", "a eq \"b\" and c eq \"d\" or"] {
        assert_eq!(parse_filter(filter), None, "{filter}");
    }
}
