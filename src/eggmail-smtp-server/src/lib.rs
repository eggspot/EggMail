mod connection;
mod conversation;
mod mail_gate;
pub mod memory;
pub mod metrics;
pub mod options;
mod received_header;
mod server;
pub mod service;

pub use mail_gate::MailGate;
pub use memory::{MemoryBudget, MemoryReservation};
pub use options::{ListenerMode, ListenerOptions, ListenerRole, ServerOptions};
pub use server::{SmtpServer, StartError};
pub use service::{Envelope, Message, MessageSizeLimit, Session, SessionHandler, SmtpService};
