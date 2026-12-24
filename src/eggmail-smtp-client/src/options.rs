use std::time::Duration;

#[derive(Debug, Clone)]
pub struct ClientOptions {
    pub host_name: String,
    pub connect_timeout: Duration,
    pub tls_handshake_timeout: Duration,
    pub greeting_timeout: Duration,
    pub command_timeout: Duration,
    pub data_start_timeout: Duration,
    pub data_block_timeout: Duration,
    pub end_of_data_timeout: Duration,
    pub transaction_timeout: Duration,
    pub slowest_bytes_per_second: u32,
    pub uses_pipelining: bool,
    pub prefers_chunking: bool,
    pub chunk_size: usize,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            host_name: "localhost".to_owned(),
            connect_timeout: Duration::from_secs(30),
            tls_handshake_timeout: Duration::from_secs(30),
            greeting_timeout: Duration::from_secs(5 * 60),
            command_timeout: Duration::from_secs(5 * 60),
            data_start_timeout: Duration::from_secs(2 * 60),
            data_block_timeout: Duration::from_secs(3 * 60),
            end_of_data_timeout: Duration::from_secs(10 * 60),
            transaction_timeout: Duration::from_secs(30 * 60),
            slowest_bytes_per_second: 4 * 1024,
            uses_pipelining: true,
            prefers_chunking: false,
            chunk_size: 256 * 1024,
        }
    }
}

impl ClientOptions {
    pub(crate) fn time_for_message(&self, length: usize) -> Duration {
        let seconds = length as u64 / u64::from(self.slowest_bytes_per_second.max(1));
        self.transaction_timeout + Duration::from_secs(seconds)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PoolLimits {
    pub max_idle: usize,
    pub max_idle_per_target: usize,
    pub idle_timeout: Duration,
    pub max_messages_per_connection: usize,
}

impl Default for PoolLimits {
    fn default() -> Self {
        Self {
            max_idle: 256,
            max_idle_per_target: 2,
            idle_timeout: Duration::from_secs(30),
            max_messages_per_connection: 100,
        }
    }
}
