use super::verdict_of;

#[test]
fn the_answer_of_the_scanner_is_understood() {
    assert_eq!(verdict_of("stream: OK\0").expect("clean"), None);
    let infected = verdict_of("stream: Eicar-Test-Signature FOUND\0").expect("infected");
    assert_eq!(infected.as_deref(), Some("Eicar-Test-Signature"));
    for problem in ["", "stream: INSTREAM size limit exceeded. ERROR\0", "UNKNOWN COMMAND"] {
        assert!(verdict_of(problem).is_err(), "{problem}");
    }
}
