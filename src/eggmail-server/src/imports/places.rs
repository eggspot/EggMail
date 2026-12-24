use eggmail_storage::records::{MailDestination, MailFolder, MailFolderResult, MailFolderRole, Mailbox};
use eggmail_storage::stores::mail::MailStore;
use time::OffsetDateTime;

use super::folder_plan::Target;
use crate::error::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub destination: MailDestination,
    pub role: MailFolderRole,
}

impl Place {
    fn of_role(role: MailFolderRole) -> Self {
        Self { destination: MailDestination::Role(role), role }
    }

    fn of_folder(folder: &MailFolder) -> Self {
        Self { destination: MailDestination::Folder(folder.id), role: folder.role }
    }
}

pub struct Places<'a> {
    mail: &'a MailStore,
    mailbox: &'a Mailbox,
    folders: Vec<MailFolder>,
}

impl<'a> Places<'a> {
    pub async fn of_mailbox(mail: &'a MailStore, mailbox: &'a Mailbox, now: OffsetDateTime) -> Result<Self> {
        let mut folders = mail.folders(mailbox.id).await?;
        if folders.is_empty() {
            mail.ensure_mailbox(mailbox.tenant_id, mailbox.id, now).await?;
            folders = mail.folders(mailbox.id).await?;
        }

        Ok(Self { mail, mailbox, folders })
    }

    pub async fn of(&mut self, target: &Target, now: OffsetDateTime) -> Result<Place> {
        let name = match target {
            Target::Role(role) => return Ok(Place::of_role(*role)),
            Target::Folder(name) => name,
        };
        let ends = name.match_indices('/').map(|(end, _)| end).chain([name.len()]);
        for path in ends.map(|end| &name[..end]) {
            if self.named(path).is_none() && !self.create(path, now).await? {
                return Ok(Place::of_role(MailFolderRole::Archive));
            }
        }

        Ok(self.named(name).map_or(Place::of_role(MailFolderRole::Archive), Place::of_folder))
    }

    fn named(&self, name: &str) -> Option<&MailFolder> {
        let name = name.to_lowercase();
        self.folders.iter().find(|folder| folder.name.to_lowercase() == name)
    }

    async fn create(&mut self, name: &str, now: OffsetDateTime) -> Result<bool> {
        match self.mail.create_folder(self.mailbox.id, name, now).await? {
            MailFolderResult::Done(folder) => self.folders.push(folder),
            MailFolderResult::NameTaken => self.folders = self.mail.folders(self.mailbox.id).await?,
            MailFolderResult::NotFound | MailFolderResult::Protected | MailFolderResult::TooMany => return Ok(false),
        }

        Ok(true)
    }
}
