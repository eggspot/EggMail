use std::sync::Arc;
use std::time::Duration;

use super::shared::Shared;
use crate::engine::{Row, Session, Statement, Value, values};
use crate::error::{Result, StorageError};
use crate::postgres::pools::{self, PostgresPools};
use crate::records::{AuthFailureCount, PeerSignal, ReceivedPeerSignal};

const FORGET_REPLICA_AFTER: Duration = Duration::from_mins(5);
const KEEP_SIGNALS_FOR: Duration = Duration::from_hours(1);
const MILLISECONDS: &str = "INTERVAL '1 millisecond'";

#[derive(Clone)]
pub struct ReplicaCoordination {
    shared: Arc<Shared>,
}

impl ReplicaCoordination {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self { shared }
    }

    pub async fn beat(&self, replica_name: &str, live_for: Duration) -> Result<Vec<String>> {
        let mut session = self.pools()?.coordinate_together().await?;
        let forget = format!(
            "DELETE FROM replica_heartbeat WHERE beat_at < clock_timestamp() - CAST($1 AS bigint) * {MILLISECONDS}"
        );
        let statements = [
            Statement::new(
                "INSERT INTO replica_heartbeat (replica_name, beat_at) VALUES ($1, clock_timestamp()) \
                 ON CONFLICT (replica_name) DO UPDATE SET beat_at = excluded.beat_at",
                values![replica_name],
            ),
            Statement::new(forget, values![milliseconds(FORGET_REPLICA_AFTER)]),
            Statement::new(
                "DELETE FROM replica_signal s WHERE NOT EXISTS \
                 (SELECT 1 FROM replica_heartbeat h WHERE h.replica_name = s.replica_name)",
                Vec::new(),
            ),
        ];
        session.finish(&statements).await?;
        let live = format!(
            "SELECT replica_name FROM replica_heartbeat \
             WHERE beat_at >= clock_timestamp() - CAST($1 AS bigint) * {MILLISECONDS} ORDER BY replica_name"
        );
        session.records(&live, &values![milliseconds(live_for)], Row::text).await
    }

    pub async fn leave(&self, replica_name: &str) -> Result<()> {
        let statements = [
            Statement::new("DELETE FROM replica_signal WHERE replica_name = $1", values![replica_name]),
            Statement::new("DELETE FROM replica_heartbeat WHERE replica_name = $1", values![replica_name]),
        ];
        self.apply(&statements).await
    }

    pub async fn publish_signals(&self, replica_name: &str, signals: &[PeerSignal]) -> Result<()> {
        let publish = format!(
            "INSERT INTO replica_signal (signal_kind, signal_key, replica_name, raised_at, valid_until, cooldown_ms) \
             VALUES ($1, $2, $3, clock_timestamp(), clock_timestamp() + CAST($4 AS bigint) * {MILLISECONDS}, $5) \
             ON CONFLICT (signal_kind, signal_key, replica_name) DO UPDATE SET raised_at = excluded.raised_at, \
             valid_until = excluded.valid_until, cooldown_ms = excluded.cooldown_ms"
        );
        let mut statements: Vec<Statement<'_>> = signals
            .iter()
            .map(|signal| {
                let (valid_for, cooldown) = (milliseconds(signal.valid_for), milliseconds(signal.cooldown));
                let parameters = values![signal.kind, &signal.key, replica_name, valid_for, cooldown];
                Statement::new(publish.as_str(), parameters)
            })
            .collect();
        let forget = format!(
            "DELETE FROM replica_signal WHERE valid_until < clock_timestamp() - CAST($1 AS bigint) * {MILLISECONDS}"
        );
        statements.push(Statement::new(forget, values![milliseconds(KEEP_SIGNALS_FOR)]));
        self.apply(&statements).await
    }

    pub async fn signals_of_others(&self, replica_name: &str) -> Result<Vec<ReceivedPeerSignal>> {
        let sql = "SELECT replica_name, signal_kind, signal_key, \
            CAST(extract(epoch FROM valid_until - clock_timestamp()) * 1000 AS bigint), cooldown_ms, raised_at \
            FROM replica_signal WHERE replica_name <> $1 AND valid_until > clock_timestamp() \
            ORDER BY replica_name, signal_key, signal_kind";
        let mut session = self.pools()?.coordinate().await?;
        session.records(sql, &values![replica_name], read_signal).await
    }

    pub async fn auth_failures(&self, key_digests: &[String], first_bucket: i64) -> Result<Vec<AuthFailureCount>> {
        if key_digests.is_empty() {
            return Ok(Vec::new());
        }

        let sql = "SELECT key_digest, bucket_index, failure_count FROM auth_failure \
            WHERE key_digest = ANY(CAST($1 AS text[])) AND bucket_index >= $2 ORDER BY key_digest, bucket_index";
        let read =
            |row: &mut Row| Ok(AuthFailureCount { key_digest: row.text()?, bucket: row.int()?, count: row.int()? });
        let parameters = [Value::list(key_digests), Value::from(first_bucket)];
        self.pools()?.coordinate().await?.records(sql, &parameters, read).await
    }

    pub async fn add_auth_failures(&self, key_digests: &[String], bucket: i64, first_kept_bucket: i64) -> Result<()> {
        let mut digests: Vec<&String> = key_digests.iter().collect();
        digests.sort_unstable();
        digests.dedup();
        if digests.is_empty() {
            return Ok(());
        }

        let statements = [
            Statement::new(
                "INSERT INTO auth_failure (key_digest, bucket_index, failure_count) \
                 SELECT digest, CAST($2 AS bigint), 1 FROM unnest(CAST($1 AS text[])) AS digest \
                 ORDER BY digest COLLATE \"C\" ON CONFLICT (key_digest, bucket_index) DO UPDATE SET \
                 failure_count = auth_failure.failure_count + 1",
                [Value::list(digests), Value::from(bucket)],
            ),
            Statement::new(
                "DELETE FROM auth_failure WHERE (key_digest, bucket_index) IN (SELECT key_digest, bucket_index \
                 FROM auth_failure WHERE bucket_index < $1 ORDER BY key_digest, bucket_index FOR UPDATE SKIP LOCKED)",
                values![first_kept_bucket],
            ),
        ];
        self.apply(&statements).await
    }

    pub async fn clear_auth_failures(&self, key_digests: &[String]) -> Result<()> {
        if key_digests.is_empty() {
            return Ok(());
        }

        let delete = Statement::new(
            "DELETE FROM auth_failure WHERE (key_digest, bucket_index) IN (SELECT key_digest, bucket_index \
             FROM auth_failure WHERE key_digest = ANY(CAST($1 AS text[])) ORDER BY key_digest, bucket_index FOR UPDATE)",
            [Value::list(key_digests)],
        );
        self.apply(&[delete]).await
    }

    async fn apply(&self, statements: &[Statement<'_>]) -> Result<()> {
        let mut session: Session = self.pools()?.coordinate_together().await?;
        let applied = session.finish(statements).await.map(drop);
        pools::end(&mut session, applied).await
    }

    fn pools(&self) -> Result<&PostgresPools> {
        self.shared
            .database
            .as_postgres()
            .ok_or_else(|| StorageError::failed("Several replicas need the PostgreSQL backend."))
    }
}

fn milliseconds(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

fn read_signal(row: &mut Row) -> Result<ReceivedPeerSignal> {
    let replica_name = row.text()?;
    let (kind, key) = (row.kind()?, row.text()?);
    let mut duration = || -> Result<Duration> { Ok(Duration::from_millis(u64::try_from(row.int()?).unwrap_or(0))) };
    let (valid_for, cooldown) = (duration()?, duration()?);
    Ok(ReceivedPeerSignal {
        replica_name,
        signal: PeerSignal { kind, key, valid_for, cooldown },
        raised_at: row.time()?,
    })
}
