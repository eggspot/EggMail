use std::time::Duration;

use bytes::Bytes;
use eggmail_http_client::{HttpRequest, Reach};
use eggmail_mime::{HeaderList, MimeMessage};
use eggmail_storage::records::{MailMessageKind, MailUpdate, MailboxPermission};
use http::{HeaderMap, HeaderValue, Method, header};
use tokio::time::timeout;
use url::Url;

use super::messages::{raw_of, unknown_message};
use super::organizing::apply;
use crate::api::answers::{self, Answer};
use crate::api::call::Call;
use crate::api::errors::ApiError;

pub const UNSUBSCRIBED: &str = "$unsubscribed";
const ONE_CLICK: &str = "List-Unsubscribe=One-Click";
const TIME_TO_ANSWER: Duration = Duration::from_secs(15);
const MAX_ANSWER_BYTES: usize = 64 * 1024;
const LONGEST_ADDRESS: usize = 2000;

#[derive(Debug, Clone, PartialEq)]
pub struct Unsubscribe {
    pub is_one_click: bool,
    pub address: Option<String>,
    pub page: Option<Url>,
}

impl Unsubscribe {
    pub fn of(headers: &HeaderList<'_>) -> Option<Self> {
        let written = headers.first_named("List-Unsubscribe")?.value().into_owned();
        let one_click = headers.first_named("List-Unsubscribe-Post").map(|header| header.value().into_owned());
        let mut unsubscribe = Self { is_one_click: false, address: None, page: None };
        for url in written.split(',').filter_map(address_in) {
            match url.scheme() {
                "mailto" => unsubscribe.address = unsubscribe.address.or_else(|| Some(url.into())),
                "https" => unsubscribe.page = unsubscribe.page.or(Some(url)),
                _ => {}
            }
        }

        let asks_one_click = one_click.is_some_and(|value| value.trim().eq_ignore_ascii_case(ONE_CLICK));
        unsubscribe.is_one_click = asks_one_click && unsubscribe.page.is_some();
        (unsubscribe.address.is_some() || unsubscribe.page.is_some()).then_some(unsubscribe)
    }
}

pub async fn unsubscribe(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let id = call.path_id("messageId").ok_or_else(unknown_message)?;
    let message = call.api.storage.mail.message(open.mailbox.id, id).await?.ok_or_else(unknown_message)?;
    let raw = raw_of(&call.api, open.mailbox.id, id).await?.ok_or_else(unknown_message)?;
    let unsubscribe = Unsubscribe::of(MimeMessage::parse(&raw).headers());
    let page = unsubscribe
        .filter(|unsubscribe| unsubscribe.is_one_click && message.kind == MailMessageKind::Received)
        .and_then(|unsubscribe| unsubscribe.page);
    let page = page.ok_or_else(|| {
        ApiError::conflict("The sender of this message offers no way to unsubscribe with one click.")
            .reason("not_one_click")
    })?;
    if !is_done(&call, &page).await {
        let detail = "The sender did not take the request. Try again later, or open the page they name.";
        return Err(ApiError::conflict(detail).reason("sender_did_not_answer"));
    }

    let mark = MailUpdate { add_keywords: vec![UNSUBSCRIBED.to_owned()], ..MailUpdate::default() };
    apply(&call.api, open.mailbox.id, &[id], mark).await?;
    answers::no_content()
}

async fn is_done(call: &Call, page: &Url) -> bool {
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/x-www-form-urlencoded"));
    let body = Bytes::from_static(ONE_CLICK.as_bytes());
    let request = HttpRequest { method: Method::POST, url: page, headers, body, reach: Reach::public() };
    let answered = async {
        let response = call.api.http.send(request).await.ok()?;
        let status = response.status;
        let _ = response.body.read(MAX_ANSWER_BYTES).await;
        Some(status.is_success())
    };
    timeout(TIME_TO_ANSWER, answered).await.ok().flatten().unwrap_or(false)
}

fn address_in(part: &str) -> Option<Url> {
    let address = part.trim().strip_prefix('<')?.strip_suffix('>')?.trim();
    let address: String = address.split_whitespace().collect();
    if address.len() > LONGEST_ADDRESS { None } else { Url::parse(&address).ok() }
}

#[cfg(test)]
mod tests;
