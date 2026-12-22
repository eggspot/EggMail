use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;

use eggmail_core::clock::Clock;
use eggmail_dns::system::{DEFAULT_RESOLV_CONF, SystemDns};
use eggmail_dns::{DnsClient, DnsResolverOptions};

use crate::error::{Result, ServerError};
use crate::settings::dns::DnsSettings;

pub fn create(settings: &DnsSettings, clock: Arc<dyn Clock>) -> Result<DnsClient> {
    let options = options_of(settings, || {
        SystemDns::discover(Path::new(DEFAULT_RESOLV_CONF), &servers_of_adapters(), true)
    })?;
    let client = DnsClient::over_network(options, clock);
    client.map_err(|error| ServerError::new(error.to_string()).caused_by(error))
}

pub fn options_of(settings: &DnsSettings, discover: impl FnOnce() -> SystemDns) -> Result<DnsResolverOptions> {
    let servers = settings.server_addresses().map_err(ServerError::new)?;
    let options = if servers.is_empty() {
        DnsResolverOptions::for_system(discover())
    } else {
        DnsResolverOptions { servers, ..DnsResolverOptions::default() }
    };
    Ok(DnsResolverOptions {
        request_dnssec_ok: settings.requests_dnssec,
        trust_authenticated_data: settings.trusts_authenticated_data,
        ..options
    })
}

#[cfg(windows)]
fn servers_of_adapters() -> Vec<IpAddr> {
    let adapters = ipconfig::get_adapters().unwrap_or_default();
    let connected = adapters.iter().filter(|adapter| adapter.oper_status() == ipconfig::OperStatus::IfOperStatusUp);
    connected.flat_map(|adapter| adapter.dns_servers()).copied().collect()
}

#[cfg(not(windows))]
fn servers_of_adapters() -> Vec<IpAddr> {
    Vec::new()
}
