pub mod automatic_replies;
pub mod delivery;
pub mod delivery_plan;
pub mod html_text;
pub mod invitations;
pub mod mail_content;
pub mod mail_writer;
pub mod metrics;
pub mod own_addresses;
pub mod person_preferences;
pub mod preferences;
pub mod purge;
pub mod quotas;
pub mod received_verdict;
pub mod sending;
pub mod sent_delivery;
pub mod sent_mail;
pub mod spam_lessons;
pub mod visible_text;
pub mod watch;

use std::time::Duration;

pub const RESTORABLE_FOR: Duration = Duration::from_hours(30 * 24);
