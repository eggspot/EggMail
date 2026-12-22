use crate::records::MessageEventType;

pub const QUEUED: &str = "queued";
pub const DEFERRED: &str = "deferred";
pub const DELIVERED: &str = "delivered";
pub const PARTIAL: &str = "partial";
pub const BOUNCED: &str = "bounced";
pub const COMPLAINED: &str = "complained";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeliveryCounts {
    pub recipients: i64,
    pub finished: i64,
    pub delivered: i64,
    pub failed: i64,
}

pub fn after_attempt(current: &str, counts: DeliveryCounts, final_event: Option<MessageEventType>) -> String {
    let all_finished = counts.finished >= counts.recipients;
    let next = match final_event {
        None if all_finished => current,
        None => DEFERRED,
        Some(_) if !all_finished => current,
        Some(_) if counts.delivered >= counts.recipients => DELIVERED,
        Some(_) if counts.delivered > 0 => PARTIAL,
        Some(_) if counts.failed > 0 => BOUNCED,
        Some(event) => event.name(),
    };
    next.to_owned()
}

pub fn after_report(current: &str, recipients: i64, event_type: MessageEventType) -> String {
    let next = match event_type {
        MessageEventType::Bounced if current == DELIVERED && recipients <= 1 => BOUNCED,
        MessageEventType::Bounced if current == DELIVERED => PARTIAL,
        MessageEventType::Complained if matches!(current, DELIVERED | PARTIAL) => COMPLAINED,
        _ => current,
    };
    next.to_owned()
}
