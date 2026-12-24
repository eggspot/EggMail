use std::time::Duration;

use eggmail_bench::arguments::Arguments;
use eggmail_bench::load::options::{Amount, Encryption, LoadOptions, Login, WeightedSize};

fn parsed(line: &str) -> Arguments {
    let arguments = line.split_whitespace().map(str::to_owned);
    Arguments::parse(arguments).unwrap_or_else(|error| panic!("{line}: {error}"))
}

fn load_options(line: &str) -> LoadOptions {
    let mut arguments = parsed(line);
    let options = LoadOptions::read(&mut arguments).unwrap_or_else(|error| panic!("{line}: {error}"));
    arguments.finish().unwrap_or_else(|error| panic!("{line}: {error}"));
    options
}

#[test]
fn options_are_read_with_a_space_or_an_equals_sign() {
    for line in ["--size 7 --tls", "--size=7 --tls", "--tls --size 7"] {
        let mut arguments = parsed(line);
        assert_eq!(arguments.value("size"), Ok(Some(7)), "{line}");
        assert_eq!(arguments.flag("tls"), Ok(true), "{line}");
        assert_eq!(arguments.finish(), Ok(()), "{line}");
    }
}

#[test]
fn a_mistyped_command_line_is_refused() {
    assert!(Arguments::parse(["size".to_owned()]).is_err());
    assert!(Arguments::parse(["--size=1".to_owned(), "--size=2".to_owned()]).is_err());
    assert!(parsed("--size").text("size").is_err());
    assert!(parsed("--size many").value::<usize>("size").is_err());
    assert!(parsed("--tls yes").flag("tls").is_err());
    assert!(parsed("--sise 7").finish().is_err());
}

#[test]
fn a_load_run_is_described_on_the_command_line() {
    assert_eq!(load_options(""), LoadOptions::default());
    let options = load_options(
        "--connections 3 --duration-s 2.5 --size-mix 1024:3,2048:1 --rcpt-domain a.test,b.test --starttls \
         --auth user:pass:word --rate 20 --persist",
    );
    let expected = LoadOptions {
        connections: 3,
        amount: Amount::Duration(Duration::from_millis(2500)),
        sizes: vec![WeightedSize { bytes: 1024, weight: 3 }, WeightedSize { bytes: 2048, weight: 1 }],
        recipient_domains: vec!["a.test".to_owned(), "b.test".to_owned()],
        encryption: Encryption::StartTls,
        login: Some(Login { user: "user".to_owned(), password: "pass:word".to_owned() }),
        messages_per_second: Some(20.0),
        reconnects_after_outages: true,
        ..LoadOptions::default()
    };
    assert_eq!(options, expected);
}

#[test]
fn a_broken_size_mix_is_refused() {
    for mix in ["1024", "1024:0", "a:1", "1024:1:2", ","] {
        let mut arguments = parsed(&format!("--size-mix {mix}"));
        assert!(LoadOptions::read(&mut arguments).is_err(), "{mix}");
    }
}
