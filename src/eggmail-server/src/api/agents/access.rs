use eggmail_mcp::tools::MailTool;
use eggmail_storage::records::{AgentSendMode, MailboxMembership, MailboxPermission};

use super::AgentCall;
use crate::api::authentication::AgentCaller;
use crate::api::errors::ApiError;
use crate::api::mail::access::OpenMailbox;
use crate::api::query::parse_id;

const NO_DRAFTS: &str = "This connection may not save drafts. The owner can allow it in the settings of the webmail.";
const NO_SENDING: &str = "This connection may not send mail. The owner can allow it in the settings of the webmail.";
const NO_ORGANIZING: &str =
    "This connection may not change or move messages. The owner can allow it in the settings of the webmail.";

impl AgentCaller {
    pub fn may_send(&self) -> bool {
        self.connection.send_mode != AgentSendMode::Never
    }

    pub fn check_use_of(&self, tool: MailTool) -> Result<(), ApiError> {
        match tool {
            MailTool::ListMailboxes
            | MailTool::SearchMessages
            | MailTool::ReadThread
            | MailTool::WaitForMessage
            | MailTool::GetAttachment => Ok(()),
            MailTool::CreateDraft => self.check_drafts(),
            MailTool::SendMessage => self.check_sending(),
            MailTool::Reply => self.check_sending().or_else(|error| self.check_drafts().map_err(|_| error)),
            MailTool::OrganizeMessages => allowed(self.connection.can_organize, NO_ORGANIZING),
        }
    }

    pub fn check_drafts(&self) -> Result<(), ApiError> {
        allowed(self.connection.can_draft, NO_DRAFTS)
    }

    pub fn check_sending(&self) -> Result<(), ApiError> {
        allowed(self.may_send(), NO_SENDING)
    }
}

fn allowed(is_allowed: bool, refusal: &'static str) -> Result<(), ApiError> {
    if is_allowed { Ok(()) } else { Err(ApiError::forbidden(refusal).reason("not_granted")) }
}

impl AgentCall<'_> {
    pub(super) async fn memberships(&self) -> Result<Vec<MailboxMembership>, ApiError> {
        let (connection, person) = (&self.caller.connection, &self.caller.person);
        let mut memberships = self.api.storage.config.mailboxes_of_user(person.user_id).await?;
        memberships.retain(|membership| {
            membership.mailbox.tenant_id == person.tenant.id && connection.mailbox_ids.contains(&membership.mailbox.id)
        });
        Ok(memberships)
    }

    pub(super) async fn open(
        &mut self,
        named: Option<&str>,
        needed: MailboxPermission,
    ) -> Result<OpenMailbox, ApiError> {
        let memberships = self.memberships().await?;
        let addresses: Vec<_> = memberships.iter().map(|membership| membership.mailbox.address.as_str()).collect();
        let named = named.map(str::trim).filter(|named| !named.is_empty());
        let id = match (named, memberships.as_slice()) {
            (_, []) => return Err(ApiError::forbidden("This connection has no mailbox to work with any more.")),
            (None, [only]) => Some(only.mailbox.id),
            (None, _) => {
                let problem = format!("There are several, name one of them: {}.", addresses.join(", "));
                return Err(ApiError::invalid("mailbox", problem));
            }
            (Some(named), _) => match parse_id(named) {
                Some(id) => Some(id),
                None => self.api.storage.config.mailbox_by_address(named).await?.map(|mailbox| mailbox.id),
            },
        };
        let id = id.filter(|id| memberships.iter().any(|membership| membership.mailbox.id == *id));
        let id = id.ok_or_else(|| {
            let problem = format!("This connection has no such mailbox. It may use: {}.", addresses.join(", "));
            ApiError::invalid("mailbox", problem)
        })?;
        self.note.mailbox_id = Some(id);
        OpenMailbox::of(self.api, self.caller.person.clone(), id, needed).await
    }
}
