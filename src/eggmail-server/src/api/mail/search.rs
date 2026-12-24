use eggmail_storage::records::{
    MailFolder, MailFolderRole, MailLabel, MailMessage, MailQuery, Mailbox, MailboxPermission, Page,
};
use uuid::Uuid;

use super::access::folders_of;
use super::search_text::{Place, SearchText};
use super::summaries::MessageSummary;
use crate::api::Api;
use crate::api::answers::{self, Answer, Listing};
use crate::api::call::Call;
use crate::api::errors::ApiError;
use crate::api::query::parse_id;

pub const MAX_SEARCH_CHARS: usize = 500;
pub const MAX_ADDRESS_CHARS: usize = 320;
const MAX_LABEL_CHARS: usize = 100;
const DEFAULT_PAGE_SIZE: usize = 50;
const MAX_PAGE_SIZE: usize = 200;

pub async fn find(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let mut query = call.query();
    let (text, place) = SearchText::parse(&query.text("q", MAX_SEARCH_CHARS).unwrap_or_default()).into_query();
    let search = MailQuery {
        folder_id: query.id("folderId"),
        from: query.text("from", MAX_ADDRESS_CHARS).or(text.from),
        is_seen: query.flag("seen").or(text.is_seen),
        is_flagged: query.flag("flagged").or(text.is_flagged),
        has_attachment: query.flag("attachment").or(text.has_attachment),
        after: query.time("after").or(text.after),
        before: query.time("before").or(text.before),
        includes_discarded: query.flag("includeDiscarded").unwrap_or(text.includes_discarded),
        limit: query.number("limit", DEFAULT_PAGE_SIZE, 1, MAX_PAGE_SIZE),
        cursor: query.cursor(),
        text: text.text,
        keyword: query.text("label", MAX_LABEL_CHARS).or(text.keyword),
    };
    query.check()?;
    let page = messages_found(&call.api, &open.mailbox, search, place).await?;
    let items = MessageSummary::of_all(&page.items, call.api.clock.now());
    answers::ok(&Listing { items, next_cursor: page.next_cursor })
}

pub async fn messages_found(
    api: &Api,
    mailbox: &Mailbox,
    mut search: MailQuery,
    place: Option<Place>,
) -> Result<Page<MailMessage>, ApiError> {
    if let (None, Some(Place::Folder(name))) = (search.folder_id, &place) {
        search.folder_id = folder_named(api, mailbox, name).await?;
        if search.folder_id.is_none() {
            return Ok(Page::empty());
        }
    }

    if let Some(wanted) = search.keyword.take() {
        let labels = api.storage.mail.labels(mailbox.id).await?;
        let Some(label) = labels.into_iter().find(|label| is_named(label, &wanted)) else {
            return Ok(Page::empty());
        };
        search.keyword = Some(label.keyword);
    }

    api.storage.mail.search(mailbox.id, &search).await.map_err(ApiError::of_page)
}

fn is_named(label: &MailLabel, wanted: &str) -> bool {
    label.keyword == wanted || parse_id(wanted) == Some(label.id) || label.name.to_lowercase() == wanted.to_lowercase()
}

pub async fn folder_named(api: &Api, mailbox: &Mailbox, name: &str) -> Result<Option<Uuid>, ApiError> {
    let wanted = name.to_lowercase();
    let has_role = |folder: &&MailFolder| folder.role != MailFolderRole::None && folder.role.name() == wanted;
    let has_name = |folder: &&MailFolder| folder.name.to_lowercase() == wanted;
    let folders = folders_of(api, mailbox).await?;
    Ok(folders.iter().find(has_role).or_else(|| folders.iter().find(has_name)).map(|folder| folder.id))
}
