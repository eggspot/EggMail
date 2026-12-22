use super::errors::ApiError;
use crate::error::ServerError;

const IN_BACKGROUND_FROM_BYTES: usize = 512 * 1024;

pub async fn run_where_it_fits<T: Send + 'static>(
    bytes: usize,
    work: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    if bytes < IN_BACKGROUND_FROM_BYTES {
        return work();
    }

    let result = tokio::task::spawn_blocking(work).await;
    result.unwrap_or_else(|error| Err(ApiError::failed(ServerError::new("work on a request stopped").caused_by(error))))
}
