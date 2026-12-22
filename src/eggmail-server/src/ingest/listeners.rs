use eggmail_smtp_server::{ListenerOptions, ListenerRole};

use crate::settings::Settings;

pub fn listener_options(settings: &Settings) -> Vec<ListenerOptions> {
    let listeners = settings.smtp.enabled_listeners().map(|(name, listener)| listener.to_options(name));
    listeners.map(|listener| with_inbound_limits(listener, settings)).collect()
}

fn with_inbound_limits(listener: ListenerOptions, settings: &Settings) -> ListenerOptions {
    let (smtp, inbound) = (&settings.smtp, &settings.inbound);
    if listener.role == ListenerRole::Submission {
        return listener;
    }
    if !inbound.enabled {
        return ListenerOptions { role: ListenerRole::Bounce, ..listener };
    }

    ListenerOptions {
        role: ListenerRole::Inbound,
        requires_auth: false,
        max_message_size: Some(inbound.largest_message(smtp.max_message_size)),
        max_recipients: Some(inbound.max_recipients + 1),
        max_connections: Some(inbound.connection_share(smtp.max_connections)),
        max_memory: Some(inbound.memory_share(smtp.max_memory)),
        max_memory_per_network: Some(inbound.memory_per_network(smtp.max_message_size)),
        max_session_duration: Some(inbound.max_session_duration),
        ..listener
    }
}
