use axum::body::to_bytes;
use axum::extract::{Request, State};
use axum::response::{IntoResponse as _, Response};
use eggmail_core::EmailAddress;
use http::{Method, StatusCode, header};
use quick_xml::Reader;
use quick_xml::events::Event;

use super::escaped;
use crate::settings::mail_clients::MailServers;

pub const PATHS: [&str; 3] =
    ["/autodiscover/autodiscover.xml", "/Autodiscover/Autodiscover.xml", "/AutoDiscover/AutoDiscover.xml"];
const MOST_BYTES: usize = 16 * 1024;
const MOST_EVENTS: usize = 200;
const ADDRESS_ELEMENT: &[u8] = b"emailaddress";

#[derive(Clone)]
pub struct Autodiscover {
    pub servers: Option<MailServers>,
    pub origin: Option<String>,
}

pub async fn answer(State(discover): State<Autodiscover>, request: Request) -> Response {
    if request.method() == Method::GET {
        let origin = discover.origin.filter(|origin| origin.starts_with("https://"));
        return match origin {
            Some(origin) => {
                let place = format!("{origin}{}", PATHS[0]);
                (StatusCode::FOUND, [(header::LOCATION, place)]).into_response()
            }
            None => StatusCode::NOT_FOUND.into_response(),
        };
    }

    let Ok(body) = to_bytes(request.into_body(), MOST_BYTES).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let address = address_in(&body);
    let settings = discover.servers.zip(address).and_then(|(servers, address)| settings_for(&servers, &address));
    match settings {
        Some(settings) => {
            let headers =
                [(header::CONTENT_TYPE, "text/xml; charset=utf-8"), (header::CACHE_CONTROL, "private, no-store")];
            (headers, settings).into_response()
        }
        None => StatusCode::BAD_REQUEST.into_response(),
    }
}

pub fn address_in(body: &[u8]) -> Option<String> {
    let mut reader = Reader::from_reader(body);
    let mut is_address = false;
    for _ in 0..MOST_EVENTS {
        match reader.read_event().ok()? {
            Event::Start(element) => {
                is_address = element.local_name().as_ref().eq_ignore_ascii_case(ADDRESS_ELEMENT);
            }
            Event::Text(text) if is_address => {
                let address = String::from_utf8(text.to_vec()).ok()?.trim().to_owned();
                return EmailAddress::parse(&address, true).ok().filter(|parsed| !parsed.is_null()).map(|_| address);
            }
            Event::End(_) => is_address = false,
            Event::Eof => return None,
            _ => {}
        }
    }

    None
}

pub fn settings_for(servers: &MailServers, address: &str) -> Option<String> {
    let (host, address) = (escaped(&servers.host), escaped(address));
    let protocol = |kind: &str, port: u16| {
        format!(
            "      <Protocol>
        <Type>{kind}</Type>
        <Server>{host}</Server>
        <Port>{port}</Port>
        <LoginName>{address}</LoginName>
        <DomainRequired>off</DomainRequired>
        <SPA>off</SPA>
        <SSL>on</SSL>
        <AuthRequired>on</AuthRequired>
      </Protocol>
"
        )
    };
    let protocols = protocol("IMAP", servers.imap_port?) + &protocol("SMTP", servers.submission_port);
    Some(format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<Autodiscover xmlns="http://schemas.microsoft.com/exchange/autodiscover/responseschema/2006">
  <Response xmlns="http://schemas.microsoft.com/exchange/autodiscover/outlook/responseschema/2006a">
    <Account>
      <AccountType>email</AccountType>
      <Action>settings</Action>
{protocols}    </Account>
  </Response>
</Autodiscover>
"#
    ))
}
