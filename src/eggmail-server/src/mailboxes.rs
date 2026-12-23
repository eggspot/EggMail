pub mod delivery;
pub mod html_text;
pub mod mail_content;
pub mod mail_writer;
pub mod metrics;
pub mod purge;
pub mod received_verdict;
pub mod sending;
pub mod sent_delivery;
pub mod sent_mail;

use std::time::Duration;

pub const RESTORABLE_FOR: Duration = Duration::from_hours(30 * 24);
