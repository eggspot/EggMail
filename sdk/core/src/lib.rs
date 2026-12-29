pub mod changes;
pub mod core;
pub mod engine;
pub mod error;
pub mod exchange;
pub mod folding;
pub mod model;
pub mod outgoing;
pub mod personal;
pub mod schema;
pub mod store;
pub mod theme;

pub use crate::core::MailCore;
pub use crate::error::CoreError;

uniffi::setup_scaffolding!();
