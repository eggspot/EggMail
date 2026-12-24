use std::time::Duration;

use eggmail_core::clock::Clock;
use eggmail_core::ids;
use eggmail_storage::stores::config::ConfigStore;
use tokio::time::sleep;

use crate::error::{Result, ServerError};

const LEASE: Duration = Duration::from_secs(30);
const WAIT_BETWEEN_LOOKS: Duration = Duration::from_millis(100);
const MAX_LOOKS: usize = 600;

pub async fn find_or_create<T, F, C>(
    config: &ConfigStore,
    clock: &dyn Clock,
    lease_name: &str,
    find: impl Fn() -> F,
    create: impl Fn() -> C,
) -> Result<T>
where
    F: Future<Output = Result<Option<T>>>,
    C: Future<Output = Result<T>>,
{
    let owner = format!("{lease_name}-{}", ids::compact(ids::new_id()));
    for _ in 0..MAX_LOOKS {
        if let Some(found) = find().await? {
            return Ok(found);
        }

        if config.acquire_lease(lease_name, &owner, LEASE, clock.now()).await?.is_some() {
            let result = match find().await {
                Ok(None) => create().await,
                Ok(Some(found)) => Ok(found),
                Err(error) => Err(error),
            };
            config.release_lease(lease_name, &owner).await?;
            return result;
        }

        sleep(WAIT_BETWEEN_LOOKS).await;
    }

    Err(ServerError::new(format!("Another replica holds the lease '{lease_name}' and created nothing in a minute.")))
}
