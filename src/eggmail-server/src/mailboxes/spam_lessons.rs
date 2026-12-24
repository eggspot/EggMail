use std::collections::HashMap;
use std::sync::Arc;

use eggmail_storage::records::{MailChangedMessage, MailFolderRole, MailMessageKind};
use eggmail_storage::stores::mail::MailStore;
use uuid::Uuid;

use crate::spam_filter::{Lesson, SpamFilter};
use crate::stored_bodies::StoredBodies;

const MAX_LESSONS: usize = 50;

#[derive(Clone)]
pub struct SpamLessons {
    filter: Option<Arc<SpamFilter>>,
    store: MailStore,
    bodies: StoredBodies,
}

struct MovedMail {
    id: Uuid,
    from_folder_id: Uuid,
    to_folder_id: Uuid,
}

impl SpamLessons {
    pub fn new(filter: Option<Arc<SpamFilter>>, store: MailStore, bodies: StoredBodies) -> Self {
        Self { filter: filter.filter(|filter| filter.learns()), store, bodies }
    }

    pub fn learn_from_move(&self, mailbox_id: Uuid, changed: &[MailChangedMessage]) {
        let Some(filter) = self.filter.clone() else {
            return;
        };
        let received = changed.iter().filter(|changed| changed.message.kind == MailMessageKind::Received);
        let moved: Vec<_> = received
            .map(|changed| MovedMail {
                id: changed.message.id,
                from_folder_id: changed.previous_folder_id,
                to_folder_id: changed.message.folder_id,
            })
            .filter(|moved| moved.from_folder_id != moved.to_folder_id)
            .collect();
        if !moved.is_empty() {
            let lessons = self.clone();
            tokio::spawn(async move { lessons.teach(&filter, mailbox_id, &moved).await });
        }
    }

    async fn teach(&self, filter: &SpamFilter, mailbox_id: Uuid, moved: &[MovedMail]) {
        let Ok(folders) = self.store.folders(mailbox_id).await else {
            return;
        };
        let roles: HashMap<_, _> = folders.iter().map(|folder| (folder.id, folder.role)).collect();
        for (message_id, lesson) in moved.iter().filter_map(|moved| lesson_of(moved, &roles)).take(MAX_LESSONS) {
            if let Ok(Some(body)) = self.store.body(mailbox_id, message_id).await
                && let Ok(raw) = self.bodies.read(body.content).await
            {
                filter.learn(lesson, raw).await;
            }
        }
    }
}

fn lesson_of(moved: &MovedMail, roles: &HashMap<Uuid, MailFolderRole>) -> Option<(Uuid, Lesson)> {
    let role_of = |folder_id: Uuid| roles.get(&folder_id).copied().unwrap_or(MailFolderRole::None);
    match (role_of(moved.from_folder_id), role_of(moved.to_folder_id)) {
        (MailFolderRole::Spam, MailFolderRole::Spam | MailFolderRole::Trash) => None,
        (_, MailFolderRole::Spam) => Some((moved.id, Lesson::Spam)),
        (MailFolderRole::Spam, _) => Some((moved.id, Lesson::Ham)),
        _ => None,
    }
}
