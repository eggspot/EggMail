use std::net::IpAddr;
use std::sync::Arc;

use eggmail_core::HttpsClient;
use eggmail_core::clock::Clock;
use eggmail_delivery::PortOfHost;
use eggmail_dns::DnsResolver;
use eggmail_http_client::{HttpClient, HttpClientOptions, HttpsRequests, Reach};
use rustls::RootCertStore;

use crate::dns_client;
use crate::error::{Result, ServerError};
use crate::imports::microsoft::MicrosoftEndpoints;
use crate::settings::Settings;

#[derive(Clone)]
pub struct Network {
    pub dns: Arc<dyn DnsResolver>,
    pub http: HttpClient,
    pub https: Arc<dyn HttpsClient>,
    pub trusted_roots: Arc<RootCertStore>,
    pub remote_port: PortOfHost,
    pub microsoft: Option<MicrosoftEndpoints>,
    pub assumed_client: Option<IpAddr>,
}

impl Network {
    pub fn of_settings(
        settings: &Settings,
        trusted_roots: Arc<RootCertStore>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self> {
        let http = HttpClient::start((*trusted_roots).clone(), HttpClientOptions::default());
        let http = http.map_err(ServerError::of)?;
        Ok(Self {
            dns: Arc::new(dns_client::create(&settings.dns, clock)?),
            https: Arc::new(HttpsRequests::new(http.clone(), Reach::public())),
            http,
            trusted_roots,
            remote_port: PortOfHost::always(settings.delivery.remote_port),
            microsoft: None,
            assumed_client: None,
        })
    }
}
