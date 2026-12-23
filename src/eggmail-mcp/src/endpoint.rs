#[cfg(test)]
mod tests;

use std::convert::Infallible;
use std::fmt::Display;
use std::sync::Arc;

use eggmail_http_client::Bytes;
use http::{Request, Response};
use http_body::Body;
use http_body_util::combinators::BoxBody;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};

use crate::server::{McpServer, ToolHost};

pub struct EndpointOptions {
    pub allowed_origin: Option<String>,
    pub max_request_bytes: usize,
}

pub struct McpEndpoint<H: ToolHost>(StreamableHttpService<McpServer<H>, NeverSessionManager>);

impl<H: ToolHost> McpEndpoint<H> {
    pub fn new(host: Arc<H>, options: EndpointOptions) -> Self {
        let config = StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true)
            .disable_allowed_hosts()
            .with_allowed_origins(options.allowed_origin.map(with_explicit_port))
            .enforce_origin_validation()
            .with_max_request_body_bytes(options.max_request_bytes);
        let server = McpServer::new(host);
        Self(StreamableHttpService::new(move || Ok(server.clone()), Arc::default(), config))
    }

    pub async fn answer<B>(&self, request: Request<B>) -> Response<BoxBody<Bytes, Infallible>>
    where
        B: Body + Send + 'static,
        B::Error: Display,
    {
        self.0.handle(request).await
    }
}

fn with_explicit_port(origin: String) -> String {
    let authority = origin.split_once("://").map_or("", |(_, authority)| authority);
    let after_address = authority.rsplit_once(']').map_or(authority, |(_, rest)| rest);
    if after_address.contains(':') {
        return origin;
    }

    let port = if origin.starts_with("http://") { 80 } else { 443 };
    format!("{origin}:{port}")
}
