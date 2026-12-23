use super::{Obeyed, Session};
use crate::command::{Listing, StatusItem};
use crate::folder_list::{append_listed, append_name, append_status, listed};
use crate::mailbox_name::SEPARATOR;
use crate::response::Outcome;
use crate::service::ImapMailbox;

const BYTES_PER_STORAGE_UNIT: u64 = 1024;

impl<M: ImapMailbox> Session<'_, M> {
    pub(super) async fn create_folder(&mut self, name: &str) -> Obeyed {
        self.require_write_access()?;
        self.mailbox.create_folder(name.strip_suffix(SEPARATOR).unwrap_or(name)).await?;
        Ok(Outcome::ok("The folder is created"))
    }

    pub(super) async fn delete_folder(&mut self, name: &str) -> Obeyed {
        self.require_write_access()?;
        let folder = self.folder_named(name).await?;
        self.mailbox.delete_folder(folder.id).await?;
        if self.selected.as_ref().is_some_and(|selected| selected.id == folder.id) {
            self.selected = None;
        }

        Ok(Outcome::ok("The folder is deleted"))
    }

    pub(super) async fn rename_folder(&mut self, from: &str, to: &str) -> Obeyed {
        self.require_write_access()?;
        let folder = self.folder_named(from).await?;
        self.mailbox.rename_folder(folder.id, to.strip_suffix(SEPARATOR).unwrap_or(to)).await?;
        Ok(Outcome::ok("The folder is renamed"))
    }

    pub(super) async fn set_subscribed(&mut self, name: &str, is_subscribed: bool) -> Obeyed {
        self.require_write_access()?;
        let folder = self.folder_named(name).await?;
        if folder.is_subscribed != is_subscribed {
            self.mailbox.set_subscribed(folder.id, is_subscribed).await?;
        }

        Ok(Outcome::ok("Done"))
    }

    pub(super) async fn list(&mut self, listing: &Listing) -> Obeyed {
        if matches!(listing.patterns.as_slice(), [pattern] if pattern.is_empty()) {
            let command = if listing.is_lsub { "LSUB" } else { "LIST" };
            self.connection.say(&format!("* {command} (\\Noselect) \"{SEPARATOR}\" \"\""));
            return Ok(Outcome::ok("Done"));
        }

        self.uses_mod_sequences |= listing.status.contains(&StatusItem::HighestModSequence);
        let folders = self.mailbox.folders().await?;
        let output = self.connection.output();
        for listed in listed(&folders, listing) {
            append_listed(output, &listed, listing.is_lsub);
            if let Some(folder) = listed.folder.filter(|_| !listing.status.is_empty()) {
                append_status(output, folder, &listing.status);
            }
        }

        Ok(Outcome::ok("These are the folders"))
    }

    pub(super) async fn status(&mut self, name: &str, items: &[StatusItem]) -> Obeyed {
        self.uses_mod_sequences |= items.contains(&StatusItem::HighestModSequence);
        let folder = self.folder_named(name).await?;
        append_status(self.connection.output(), &folder, items);
        Ok(Outcome::ok("This is the status"))
    }

    pub(super) async fn quota(&mut self, root: &str) -> Obeyed {
        if !root.is_empty() {
            return Ok(Outcome::no("There is no such quota").with_code("NONEXISTENT"));
        }

        self.report_quota().await?;
        Ok(Outcome::ok("This is the quota"))
    }

    pub(super) async fn quota_root(&mut self, name: &str) -> Obeyed {
        let folder = self.folder_named(name).await?;
        let output = self.connection.output();
        output.extend_from_slice(b"* QUOTAROOT ");
        append_name(output, &folder.name);
        output.extend_from_slice(b" \"\"\r\n");
        self.report_quota().await?;
        Ok(Outcome::ok("This is the quota"))
    }

    async fn report_quota(&mut self) -> Obeyed<()> {
        let quota = self.mailbox.quota().await?;
        let used = quota.used_bytes.div_ceil(BYTES_PER_STORAGE_UNIT);
        let storage = quota.limit_bytes.map(|limit| format!("STORAGE {used} {}", limit / BYTES_PER_STORAGE_UNIT));
        self.connection.say(&format!("* QUOTA \"\" ({})", storage.unwrap_or_default()));
        Ok(())
    }
}
