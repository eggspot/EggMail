use std::net::IpAddr;

use rustls::pki_types::ServerName;
use url::{Host, Url};

use crate::error::HttpError;
use crate::reach::Reach;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Target {
    pub(crate) is_encrypted: bool,
    pub(crate) host: Host<String>,
    pub(crate) port: u16,
    pub(crate) reach: Reach,
}

impl Target {
    pub(crate) fn of(url: &Url, reach: Reach) -> Result<Self, HttpError> {
        let is_encrypted = match url.scheme() {
            "https" => true,
            "http" => false,
            _ => return Err(HttpError::UnsupportedUrl),
        };
        let host = url.host().ok_or(HttpError::UnsupportedUrl)?.to_owned();
        let port = url.port_or_known_default().ok_or(HttpError::UnsupportedUrl)?;
        Ok(Self { is_encrypted, host, port, reach })
    }

    pub(crate) fn literal_address(&self) -> Option<IpAddr> {
        match &self.host {
            Host::Domain(_) => None,
            Host::Ipv4(address) => Some(IpAddr::V4(*address)),
            Host::Ipv6(address) => Some(IpAddr::V6(*address)),
        }
    }

    pub(crate) fn server_name(&self) -> Result<ServerName<'static>, HttpError> {
        match &self.host {
            Host::Domain(name) => {
                let name = name.trim_end_matches('.').to_owned();
                ServerName::try_from(name).map_err(|_| HttpError::UnsupportedUrl)
            }
            Host::Ipv4(address) => Ok(IpAddr::V4(*address).into()),
            Host::Ipv6(address) => Ok(IpAddr::V6(*address).into()),
        }
    }
}
