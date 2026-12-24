pub fn matches(subscribed: &[String], event_type: &str) -> bool {
    subscribed.iter().any(|subscription| subscription == "*" || subscription == event_type)
}
