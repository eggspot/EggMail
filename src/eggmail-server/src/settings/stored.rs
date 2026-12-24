use std::time::Duration;

use eggmail_storage::Result;
use eggmail_storage::stores::config::ConfigStore;
use serde_json::Value;

use super::values::time_span_text;

const LIFETIME_KEY: &str = "Queue:MaxLifetime";
const LIFETIME_IN_DAYS_KEY: &str = "Queue:MaxLifetimeDays";
const LONGEST_LIFETIME_DAYS: u64 = 3650;

pub async fn stored_settings(config: &ConfigStore) -> Result<Vec<(String, String)>> {
    let rows = config.settings(None).await?;
    let settings = rows.iter().filter(|row| row.tenant_id.is_none() && is_setting_key(&row.key));
    Ok(settings.filter_map(|row| setting_of(&row.key, &scalar(&row.value_json)?)).collect())
}

fn setting_of(key: &str, value: &str) -> Option<(String, String)> {
    if !key.eq_ignore_ascii_case(LIFETIME_IN_DAYS_KEY) {
        return Some((key.to_owned(), value.to_owned()));
    }

    let days = value.parse::<u64>().ok().filter(|days| (1..LONGEST_LIFETIME_DAYS).contains(days))?;
    Some((LIFETIME_KEY.to_owned(), time_span_text(Duration::from_hours(days * 24))))
}

pub fn scalar(json: &str) -> Option<String> {
    match serde_json::from_str(json).ok()? {
        Value::String(text) => Some(text),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(value) => Some(value.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

fn is_setting_key(key: &str) -> bool {
    let is_name = |name: &str| {
        name.starts_with(|c: char| c.is_ascii_alphabetic()) && name.bytes().all(|byte| byte.is_ascii_alphanumeric())
    };
    key.contains(':') && key.split(':').all(is_name)
}
