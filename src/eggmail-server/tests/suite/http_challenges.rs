use std::sync::Arc;
use std::time::Duration;

use eggmail_core::LogLevel;
use eggmail_server::tls::acme::http_challenges::{HttpChallenges, REFRESH_INTERVAL, is_plausible_token};
use eggmail_storage::records::AcmeRenewal;

use crate::stores::{HOUR, MINUTE, TestStore, only};

const FIRST_TOKEN: &str = "token-a-0123456789abcdefghij";
const SECOND_TOKEN: &str = "token-b-0123456789abcdefghij";

fn replica(store: &TestStore) -> HttpChallenges {
    HttpChallenges::new(store.config.clone(), Arc::clone(&store.clock) as _, Arc::clone(&store.log) as _)
}

fn failed_renewal(store: &TestStore) -> AcmeRenewal {
    AcmeRenewal {
        certificate_name: "default".to_owned(),
        status: "failed".to_owned(),
        last_attempt_at: Some(store.now()),
        next_attempt_at: Some(store.now() + HOUR),
        failures: 3,
        last_error: Some("an earlier problem".to_owned()),
        challenge_state_json: None,
        advice_json: Some("{\"thumbprint\":\"ab\"}".to_owned()),
    }
}

async fn stored_renewal(store: &TestStore) -> AcmeRenewal {
    only(store.config.acme_renewals().await.expect("the renewals are readable"))
}

on_both_stores! {
    async fn a_token_published_by_one_replica_is_answered_by_another_until_it_is_removed(store) {
        let (ordering, other) = (replica(&store), replica(&store));
        ordering.publish("default", FIRST_TOKEN, "a.thumbprint").await.expect("published");
        assert_eq!(ordering.find(FIRST_TOKEN).await.as_deref(), Some("a.thumbprint"));
        assert_eq!(other.find(FIRST_TOKEN).await.as_deref(), Some("a.thumbprint"));

        ordering.remove("default", FIRST_TOKEN).await.expect("removed");
        store.clock.advance(REFRESH_INTERVAL);
        assert_eq!(ordering.find(FIRST_TOKEN).await, None);
        assert_eq!(other.find(FIRST_TOKEN).await, None);
        assert_eq!(stored_renewal(&store).await.challenge_state_json, None);
    }

    async fn publishing_changes_only_the_challenge_state_of_the_renewal(store) {
        let before = failed_renewal(&store);
        store.config.upsert_acme_renewal(&before).await.expect("saved");
        let challenges = replica(&store);
        challenges.publish("default", FIRST_TOKEN, "a.thumbprint").await.expect("published");
        let published = stored_renewal(&store).await;
        assert!(published.challenge_state_json.as_deref().is_some_and(|state| state.contains(FIRST_TOKEN)));
        assert_eq!(AcmeRenewal { challenge_state_json: None, ..published }, before);

        challenges.remove("default", FIRST_TOKEN).await.expect("removed");
        assert_eq!(stored_renewal(&store).await, before);
    }

    async fn tokens_of_different_certificates_are_kept_apart_and_all_answered(store) {
        let (ordering, other) = (replica(&store), replica(&store));
        ordering.publish("default", FIRST_TOKEN, "a").await.expect("published");
        ordering.publish("acme:other.example", SECOND_TOKEN, "b").await.expect("published");
        assert_eq!(other.find(FIRST_TOKEN).await.as_deref(), Some("a"));
        assert_eq!(other.find(SECOND_TOKEN).await.as_deref(), Some("b"));

        ordering.remove("default", FIRST_TOKEN).await.expect("removed");
        store.clock.advance(REFRESH_INTERVAL);
        assert_eq!(other.find(FIRST_TOKEN).await, None);
        assert_eq!(other.find(SECOND_TOKEN).await.as_deref(), Some("b"));
    }

    async fn a_token_nobody_removed_is_no_longer_answered_after_two_hours(store) {
        let (ordering, other) = (replica(&store), replica(&store));
        ordering.publish("default", FIRST_TOKEN, "a").await.expect("published");
        store.clock.advance(2 * HOUR - Duration::from_secs(1));
        assert!(other.find(FIRST_TOKEN).await.is_some());
        store.clock.advance(Duration::from_secs(1));
        assert_eq!(ordering.find(FIRST_TOKEN).await, None);
        assert_eq!(other.find(FIRST_TOKEN).await, None);

        ordering.publish("default", SECOND_TOKEN, "b").await.expect("published");
        let state = stored_renewal(&store).await.challenge_state_json.expect("a state");
        assert!(state.contains(SECOND_TOKEN) && !state.contains(FIRST_TOKEN), "{state}");
    }

    async fn damaged_challenge_state_answers_nothing_and_does_not_stop_publishing(store) {
        for damaged in [
            "not json",
            "{}",
            "{\"http01\":null}",
            "{\"http01\":[{\"token\":\"token-a-0123456789abcdefghij\"}]}",
            "{\"http01\":[{\"token\":\"token-a-0123456789abcdefghij\",\"keyAuthorization\":\"x\",\
             \"expiresAt\":\"soon\"}]}",
            "[1,2,3]",
        ] {
            store.config.set_acme_challenge_state("default", Some(damaged)).await.expect("saved");
            store.clock.advance(REFRESH_INTERVAL);
            let challenges = replica(&store);
            assert_eq!(challenges.find(FIRST_TOKEN).await, None, "{damaged}");
            challenges.publish("default", FIRST_TOKEN, "a").await.expect("published");
            assert_eq!(replica(&store).find(FIRST_TOKEN).await.as_deref(), Some("a"), "{damaged}");
        }
    }

    async fn guesses_read_the_store_at_most_once_per_interval(store) {
        let (ordering, other) = (replica(&store), replica(&store));
        assert_eq!(other.find("a-guess-0123456789abcdefghij").await, None);
        ordering.publish("default", FIRST_TOKEN, "a").await.expect("published");
        store.clock.advance(REFRESH_INTERVAL - Duration::from_millis(1));
        assert_eq!(other.find(FIRST_TOKEN).await, None);
        store.clock.advance(Duration::from_millis(1));
        assert_eq!(other.find(FIRST_TOKEN).await.as_deref(), Some("a"));
    }

    async fn while_the_store_is_down_the_ordering_replica_still_answers(store) {
        let challenges = replica(&store);
        challenges.publish("default", FIRST_TOKEN, "a").await.expect("published");
        store.storage.close().await;
        assert_eq!(challenges.find(FIRST_TOKEN).await.as_deref(), Some("a"));

        let warnings = || {
            let entries = store.log.at(LogLevel::Warning).into_iter();
            entries.filter(|entry| entry.message.contains("could not be read from the store")).count()
        };
        for (wait, expected) in [(Duration::ZERO, 1), (REFRESH_INTERVAL, 1), (MINUTE, 2)] {
            store.clock.advance(wait);
            assert_eq!(challenges.find(SECOND_TOKEN).await, None);
            assert_eq!(warnings(), expected);
        }
    }

    async fn text_that_is_not_a_token_is_not_published(store) {
        let challenges = replica(&store);
        for token in ["", "short", "has.dots.in.it.0123456789", "../../../etc/passwd-0123456789", &"a".repeat(257)] {
            let error = challenges.publish("default", token, "a").await.expect_err("refused");
            assert_eq!(error.message, "The CA sent an HTTP-01 token that is not valid base64url text.");
            assert_eq!(challenges.find(token).await, None);
        }

        assert!(store.config.acme_renewals().await.expect("readable").is_empty());
    }
}

#[test]
fn a_plausible_token_is_16_to_256_characters_of_base64url_text() {
    for token in ["a".repeat(16), "Z9-_".repeat(64), FIRST_TOKEN.to_owned()] {
        assert!(is_plausible_token(&token), "{token}");
    }

    for token in
        ["with space 0123456789", "équals-0123456789", "dots.0123456789abcdef", &"a".repeat(15), &"a".repeat(257)]
    {
        assert!(!is_plausible_token(token), "{token}");
    }
}
