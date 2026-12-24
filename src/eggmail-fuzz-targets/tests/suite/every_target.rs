use eggmail_fuzz_targets::corpus::{regressions, seeds};
use eggmail_fuzz_targets::{Mutator, dictionary};

use crate::support::guarded;

const MUTATION_SEED: u64 = 20_261_013;
const MOST_PREFIXES: usize = 200;

macro_rules! test_every_target {
    ($($test:ident: $name:literal,)*) => {
        pub(crate) const TESTED: &[&str] = &[$($name),*];

        mod the_corpus_and_the_regressions_run_clean {
            $(#[test] fn $test() { super::saved_inputs_run_clean($name); })*
        }

        mod every_prefix_of_a_seed_runs_clean {
            $(#[test] fn $test() { super::prefixes_run_clean($name); })*
        }

        mod seeded_mutations_run_clean {
            $(#[test] fn $test() { super::mutations_run_clean($name); })*
        }
    };
}

test_every_target! {
    auth_headers: "auth-headers",
    calendar: "calendar",
    dane: "dane",
    dav: "dav",
    dkim: "dkim",
    dmarc_aggregate: "dmarc-aggregate",
    dns_message: "dns-message",
    dsn_arf: "dsn-arf",
    eightbit_downgrade: "eightbit-downgrade",
    imap_command: "imap-command",
    imported_mail: "imported-mail",
    message_builder: "message-builder",
    mime: "mime",
    mta_sts: "mta-sts",
    office_file: "office-file",
    passkey: "passkey",
    proxy_header: "proxy-header",
    smtp_client: "smtp-client",
    smtp_protocol: "smtp-protocol",
    smtp_session: "smtp-session",
    spf: "spf",
    tls_rpt: "tls-rpt",
    verp: "verp",
}

fn saved_inputs_run_clean(name: &'static str) {
    guarded(name, move |runner| {
        for file in seeds(name).into_iter().chain(regressions(name)) {
            runner.run(file.name, &file.content);
        }
    });
}

fn prefixes_run_clean(name: &'static str) {
    guarded(name, move |runner| {
        if runner.target.uses_network {
            return;
        }

        for seed in seeds(name) {
            for length in (0..seed.content.len()).step_by(1 + seed.content.len() / MOST_PREFIXES) {
                runner.run(format!("the first {length} bytes of {}", seed.name), &seed.content[..length]);
            }
        }
    });
}

fn mutations_run_clean(name: &'static str) {
    guarded(name, move |runner| {
        let seeds = seeds(name).into_iter().map(|seed| seed.content).collect();
        let mut mutator = Mutator::new(MUTATION_SEED, seeds, dictionary::tokens(name), runner.target.max_length);
        for number in 0..runner.target.mutations {
            runner.run(format!("mutation {number}"), &mutator.next_input());
        }
    });
}
