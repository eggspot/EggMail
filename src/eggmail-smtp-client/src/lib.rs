mod channel;
pub mod connection;
pub mod error;
pub mod metrics;
pub mod options;
pub mod pool;
pub mod target;
mod transaction;

pub use connection::{SmtpConnection, TlsSession};
pub use error::{ClientError, ClientErrorKind, Stage};
pub use options::{ClientOptions, PoolLimits};
pub use pool::ConnectionPool;
pub use target::{Credentials, Target, TlsStart};
pub use transaction::{Envelope, LocalFailure, Outcome, RecipientReply, SendReport};
