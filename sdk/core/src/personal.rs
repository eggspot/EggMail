use serde::{Deserialize, Serialize};

use crate::exchange::encoded;

const PREFIX: &str = "/api/v1/mail";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Own,
    Write,
    #[serde(other)]
    Read,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum AttendeeAnswer {
    Accepted,
    Tentative,
    Declined,
    #[serde(other)]
    Waiting,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct Calendar {
    pub id: String,
    pub name: String,
    pub color: String,
    #[serde(default)]
    pub is_default: bool,
    pub access: Access,
    #[serde(default)]
    pub owner: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEntry {
    pub event_id: String,
    pub calendar_id: String,
    #[serde(default)]
    pub occurrence: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub location: Option<String>,
    pub starts_at: String,
    pub ends_at: String,
    pub start: String,
    pub end: String,
    pub is_all_day: bool,
    #[serde(default)]
    pub is_cancelled: bool,
    #[serde(default)]
    pub is_repeating: bool,
    #[serde(default)]
    pub my_answer: Option<AttendeeAnswer>,
    #[serde(default)]
    pub may_open: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct Attendee {
    pub address: String,
    #[serde(default)]
    pub name: Option<String>,
    pub answer: AttendeeAnswer,
    #[serde(default)]
    pub is_optional: bool,
    #[serde(default)]
    pub is_me: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEvent {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub calendar_id: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub location: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    pub start: String,
    pub end: String,
    #[serde(default)]
    pub time_zone: Option<String>,
    pub is_all_day: bool,
    pub starts_at: String,
    pub ends_at: String,
    #[serde(default)]
    pub is_free: bool,
    #[serde(default)]
    pub is_private: bool,
    #[serde(default)]
    pub recurrence: Option<String>,
    #[serde(default)]
    pub is_repeating: bool,
    #[serde(default)]
    pub reminders: Vec<i64>,
    #[serde(default)]
    pub attendees: Vec<Attendee>,
    #[serde(default)]
    pub is_organizer: bool,
    #[serde(default)]
    pub may_change: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, uniffi::Record)]
pub struct Guest {
    pub address: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct EventDraft {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calendar_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mailbox_id: Option<String>,
    pub summary: String,
    pub description: Option<String>,
    pub location: Option<String>,
    pub url: Option<String>,
    pub start: String,
    pub end: String,
    pub time_zone: Option<String>,
    pub is_free: bool,
    pub is_private: bool,
    pub recurrence: Option<String>,
    pub reminders: Vec<i64>,
    pub attendees: Vec<Guest>,
    pub language: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ContactEntry {
    pub value: String,
    #[serde(default)]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct ContactCard {
    #[serde(default, skip_serializing)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub given_name: Option<String>,
    #[serde(default)]
    pub family_name: Option<String>,
    #[serde(default)]
    pub nickname: Option<String>,
    #[serde(default)]
    pub organization: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub emails: Vec<ContactEntry>,
    #[serde(default)]
    pub phones: Vec<ContactEntry>,
    #[serde(default)]
    pub addresses: Vec<ContactEntry>,
    #[serde(default)]
    pub birthday: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default, skip_serializing)]
    pub owner: Option<String>,
    #[serde(default, skip_serializing)]
    pub may_change: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct Colleague {
    pub name: String,
    pub address: String,
    #[serde(default)]
    pub is_group: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum EventScope {
    One,
    Following,
    All,
}

#[uniffi::export]
pub fn body_of_event(event: &EventDraft) -> String {
    serde_json::to_string(event).unwrap_or_default()
}

#[uniffi::export]
pub fn body_of_contact(card: &ContactCard) -> String {
    serde_json::to_string(card).unwrap_or_default()
}

#[uniffi::export]
pub fn path_of_event(event_id: &str, occurrence: Option<String>, scope: EventScope) -> String {
    let base = format!("{PREFIX}/calendar-events/{event_id}");
    let scope = match scope {
        EventScope::One => "one",
        EventScope::Following => "following",
        EventScope::All => return base,
    };
    occurrence.map_or(base.clone(), |day| format!("{base}?occurrence={}&scope={scope}", encoded(&day)))
}

pub(crate) const CALENDARS: &str = "/api/v1/mail/calendars";
pub(crate) const CONTACTS: &str = "/api/v1/mail/contacts?limit=1000";
pub(crate) const DIRECTORY: &str = "/api/v1/mail/directory?limit=1000";

pub(crate) fn path_of_entries(from: &str, to: &str) -> String {
    format!("{PREFIX}/calendar-events?from={}&to={}", encoded(from), encoded(to))
}

pub(crate) fn path_of_opened_event(event_id: &str, occurrence: Option<&str>) -> String {
    let base = format!("{PREFIX}/calendar-events/{event_id}");
    occurrence.map_or(base.clone(), |day| format!("{base}?occurrence={}", encoded(day)))
}
