use axum::extract::{Request, State};
use axum::response::{IntoResponse as _, Response};
use http::{StatusCode, header};
use url::form_urlencoded;

use super::escaped;
use crate::domains::names;
use crate::settings::mail_clients::MailServers;
use crate::web::host_name_of;

pub const PATHS: [&str; 2] = ["/mail/config-v1.1.xml", "/.well-known/autoconfig/mail/config-v1.1.xml"];
const HOST_PREFIX: &str = "autoconfig.";
const ADDRESS_FIELD: &str = "emailaddress";

pub async fn answer(State(servers): State<Option<MailServers>>, request: Request) -> Response {
    let config = servers.and_then(|servers| config_of(&servers, asked_domain(&request).as_deref()));
    let Some(config) = config else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let headers = [(header::CONTENT_TYPE, "text/xml; charset=utf-8"), (header::CACHE_CONTROL, "public, max-age=300")];
    (headers, config).into_response()
}

fn asked_domain(request: &Request) -> Option<String> {
    let query = request.uri().query().unwrap_or_default();
    let address = form_urlencoded::parse(query.as_bytes()).find(|(name, _)| name == ADDRESS_FIELD);
    let domain = address.and_then(|(_, address)| names::normalize(address.rsplit_once('@')?.1));
    domain.or_else(|| names::normalize(host_name_of(request)?.strip_prefix(HOST_PREFIX)?))
}

pub fn config_of(servers: &MailServers, domain: Option<&str>) -> Option<String> {
    let imap_port = servers.imap_port?;
    let (host, submission_port) = (escaped(&servers.host), servers.submission_port);
    let domain = escaped(domain.unwrap_or(&servers.host));
    Some(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<clientConfig version="1.1">
  <emailProvider id="{domain}">
    <domain>{domain}</domain>
    <displayName>{domain}</displayName>
    <displayShortName>{domain}</displayShortName>
    <incomingServer type="imap">
      <hostname>{host}</hostname>
      <port>{imap_port}</port>
      <socketType>SSL</socketType>
      <username>%EMAILADDRESS%</username>
      <authentication>password-cleartext</authentication>
    </incomingServer>
    <outgoingServer type="smtp">
      <hostname>{host}</hostname>
      <port>{submission_port}</port>
      <socketType>SSL</socketType>
      <username>%EMAILADDRESS%</username>
      <authentication>password-cleartext</authentication>
    </outgoingServer>
  </emailProvider>
</clientConfig>
"#
    ))
}
