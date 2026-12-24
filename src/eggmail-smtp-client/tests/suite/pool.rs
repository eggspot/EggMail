use std::sync::Arc;
use std::time::Duration;

use eggmail_core::SystemClock;
use eggmail_smtp_client::{ClientErrorKind, ConnectionPool, PoolLimits, SmtpConnection, Target};
use eggmail_testkit::{ManualClock, ScriptedServer};
use eggmail_tls::TlsRequirements;
use time::macros::datetime;

use crate::support::{HOST, Receiver, envelope_to, message, options, plain, start_pool, trust};

async fn send_one(connection: &mut SmtpConnection, recipient: &str) -> bool {
    let report = connection.send(&envelope_to(&[recipient]), message("Hello\r\n").as_bytes()).await;
    report.expect("a report").is_delivered()
}

async fn send_through(pool: &ConnectionPool, target: &Target, recipient: &str) -> bool {
    let mut connection = pool.rent(target).await.expect("a connection");
    let is_delivered = send_one(&mut connection, recipient).await;
    pool.give_back(connection).await;
    is_delivered
}

#[tokio::test]
async fn a_connection_is_reused_until_it_is_dropped() {
    let receiver = Receiver::start();
    let pool = start_pool(PoolLimits::default());
    let target = receiver.plain_target();
    for _ in 0..5 {
        assert!(send_through(&pool, &target, "r@dest.example").await);
    }

    assert_eq!((receiver.connection_count(), receiver.messages().len(), pool.idle_connections()), (1, 5, 1));
    drop(pool.rent(&target).await.expect("the idle connection"));
    assert_eq!(pool.idle_connections(), 0);
    let _fresh = pool.rent(&target).await.expect("a new connection");
    assert_eq!(receiver.connection_count(), 2);
}

#[tokio::test]
async fn a_connection_carries_its_maximum_number_of_messages() {
    let receiver = Receiver::start();
    let pool = start_pool(PoolLimits { max_messages_per_connection: 2, ..PoolLimits::default() });
    let target = receiver.plain_target();
    for recipient in ["r1@d.example", "bad@d.example", "r2@d.example", "r3@d.example", "r4@d.example", "r5@d.example"] {
        assert_eq!(send_through(&pool, &target, recipient).await, !recipient.starts_with("bad"));
    }

    assert_eq!((receiver.connection_count(), receiver.messages().len(), pool.idle_connections()), (3, 5, 1));
}

#[tokio::test]
async fn many_senders_share_a_pool_and_leave_no_more_than_its_limit() {
    let receiver = Receiver::start();
    let pool = start_pool(PoolLimits { max_idle_per_target: 4, ..PoolLimits::default() });
    let target = receiver.plain_target();
    let senders: Vec<_> = (0..40)
        .map(|number| {
            let (pool, target) = (Arc::clone(&pool), target.clone());
            tokio::spawn(async move { send_through(&pool, &target, &format!("r{number}@dest.example")).await })
        })
        .collect();
    for sender in senders {
        assert!(sender.await.expect("a finished sender"));
    }

    assert_eq!(receiver.messages().len(), 40);
    assert!((1..=4).contains(&pool.idle_connections()));
}

#[tokio::test]
async fn a_connection_is_reused_only_for_the_same_credentials_and_the_same_tls() {
    let receiver = Receiver::start();
    let pool = start_pool(PoolLimits::default());
    assert!(send_through(&pool, &receiver.relay_target("secret"), "r@dest.example").await);
    let error = pool.rent(&receiver.relay_target("rotated")).await.err().expect("a wrong password");
    assert!(matches!(&error.kind, ClientErrorKind::Refused(reply) if reply.code() == 535), "{error}");
    let connection_count = receiver.connection_count();
    assert!(send_through(&pool, &receiver.relay_target("secret"), "r@dest.example").await);
    assert_eq!(receiver.connection_count(), connection_count);

    let encrypted = receiver.target(TlsRequirements::encrypted(HOST));
    let verified = receiver.target(TlsRequirements::verified(HOST));
    for (target, new_connections) in [(&encrypted, 1), (&verified, 2), (&encrypted, 2), (&verified, 2)] {
        assert!(send_through(&pool, target, "r@dest.example").await);
        assert_eq!(receiver.connection_count(), connection_count + new_connections);
    }
}

#[tokio::test]
async fn an_idle_connection_that_is_old_or_closed_by_the_server_is_replaced() {
    let receiver = Receiver::start();
    let clock = Arc::new(ManualClock::starting_at(datetime!(2026-12-22 12:00 UTC)));
    let limits = PoolLimits { idle_timeout: Duration::from_secs(30), ..PoolLimits::default() };
    let pool = ConnectionPool::start(options(), limits, trust(), clock.clone());
    let target = receiver.plain_target();
    assert!(send_through(&pool, &target, "r@dest.example").await);
    clock.advance(Duration::from_secs(29));
    assert!(send_through(&pool, &target, "r@dest.example").await);
    assert_eq!(receiver.connection_count(), 1);
    clock.advance(Duration::from_secs(30));
    assert!(send_through(&pool, &target, "r@dest.example").await);
    assert_eq!(receiver.connection_count(), 2);

    let forgetful = Receiver::with_options(|options| options.command_timeout = Duration::from_millis(200));
    let target = forgetful.plain_target();
    assert!(send_through(&pool, &target, "r@dest.example").await);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(send_through(&pool, &target, "r@dest.example").await);
    assert_eq!(forgetful.connection_count(), 2);
}

#[tokio::test]
async fn expired_connections_are_closed_without_being_asked_for() {
    let receiver = Receiver::start();
    let limits = PoolLimits { idle_timeout: Duration::from_millis(100), ..PoolLimits::default() };
    let pool = ConnectionPool::start(options(), limits, trust(), Arc::new(SystemClock));
    assert!(send_through(&pool, &receiver.plain_target(), "r@dest.example").await);
    for _ in 0..200 {
        if pool.idle_connections() == 0 {
            return;
        }

        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    panic!("the connection was never closed");
}

#[tokio::test]
async fn a_closed_pool_says_goodbye_and_keeps_nothing() {
    let receiver = Receiver::start();
    let pool = start_pool(PoolLimits::default());
    let target = receiver.plain_target();
    let late = pool.rent(&target).await.expect("a connection");
    assert!(send_through(&pool, &target, "r@dest.example").await);
    pool.close().await;
    assert_eq!(pool.idle_connections(), 0);
    pool.give_back(late).await;
    assert_eq!(pool.idle_connections(), 0);
}

#[tokio::test]
async fn a_server_that_refuses_to_reset_is_not_kept() {
    let server = ScriptedServer::start(|mut peer| async move {
        peer.send("220 x ESMTP\r\n").await?;
        peer.answer("250 x\r\n").await?;
        assert_eq!(peer.answer("500 no\r\n").await?, "RSET");
        peer.wait_for_close().await
    })
    .await;
    let pool = start_pool(PoolLimits::default());
    let connection = pool.rent(&plain(server.address)).await.expect("a connection");
    pool.give_back(connection).await;
    assert_eq!(pool.idle_connections(), 0);
}
