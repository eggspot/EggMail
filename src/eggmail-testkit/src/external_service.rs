use std::env;

const ALL_ARE_REQUIRED: &str = "EGGMAIL_REQUIRE_EXTERNAL_TESTS";

pub fn external_service(variable: &str) -> Option<String> {
    let place = env::var(variable).ok().filter(|place| !place.is_empty());
    let is_required = env::var(ALL_ARE_REQUIRED).is_ok_and(|value| value == "1");
    assert!(place.is_some() || !is_required, "{ALL_ARE_REQUIRED} is set, but {variable} names no server");
    place
}
