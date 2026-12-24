use bytes::Bytes;
use eggmail_core::ids;
use eggmail_storage::records::{
    AcceptedMessage, BodyKind, BodyReference, BodyToMove, DeliveryOutcome, InboundActionKind, MailFlags,
    MailFolderRole, NewMailMessage, ObjectDeletion, StoredBody, SwitchRole, SwitchStage, SwitchState,
};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::harness::{DAY, HOUR, MINUTE, TENANT_A, TestStore, only, sorted};
use crate::inbound::{add_receiving_domain, inbound};
use crate::mail::TestMailbox;

const EVERY_KIND: [BodyKind; 3] = BodyKind::ALL;

async fn keep_body(store: &TestStore, kind: BodyKind) -> (BodyReference, Bytes) {
    match kind {
        BodyKind::Retained => {
            let message = store.accept(AcceptedMessage { retain_raw: true, ..store.message() }).await;
            store.record(&store.claim_one().await, DeliveryOutcome::Delivered).await;
            (BodyReference::Retained { message_id: message.message_id }, message.raw)
        }
        BodyKind::Inbound => {
            let name = format!("{}.example", ids::new_id().simple());
            let domain = add_receiving_domain(store, TENANT_A, &name).await;
            let draft = inbound(store, &domain, InboundActionKind::Store, store.now());
            store.inbound.accept(vec![draft.clone()]).await.expect("the message is accepted");
            (BodyReference::Inbound { message_id: draft.id }, draft.raw)
        }
        BodyKind::Mail => {
            let mailbox = TestMailbox::create(store).await;
            let raw = store.raw(500);
            let message = mailbox.add(NewMailMessage { raw: raw.clone(), ..mailbox.message("Hello") }).await;
            (BodyReference::Mail { mailbox_id: mailbox.id, body_id: message.id }, raw)
        }
    }
}

async fn read_body(store: &TestStore, reference: BodyReference) -> Option<StoredBody> {
    match reference {
        BodyReference::Retained { message_id } => {
            store.history.retained_raw(TENANT_A, message_id).await.expect("the history is readable")
        }
        BodyReference::Inbound { message_id } => {
            store.inbound.raw(TENANT_A, message_id).await.expect("the body is readable")
        }
        BodyReference::Mail { mailbox_id, body_id } => TestMailbox { store, id: mailbox_id }.body(body_id).await,
    }
}

async fn remove_body(store: &TestStore, reference: BodyReference) {
    match reference {
        BodyReference::Retained { .. } => {
            store.clock.advance(8 * DAY);
            store.maintain().await;
        }
        BodyReference::Inbound { message_id } => {
            assert!(store.inbound.delete(TENANT_A, message_id).await.expect("the message is deleted"));
        }
        BodyReference::Mail { mailbox_id, body_id } => {
            TestMailbox { store, id: mailbox_id }.delete(&[body_id]).await;
        }
    }

    assert_eq!(read_body(store, reference).await, None);
}

async fn to_move(store: &TestStore, kind: BodyKind) -> Vec<BodyToMove> {
    store.bodies.bodies_to_move(kind, 100).await.expect("the bodies are readable")
}

async fn complete_move(store: &TestStore, reference: BodyReference, object_key: &str) -> bool {
    store.bodies.complete_move(reference, object_key).await.expect("the move is answered")
}

async fn due(store: &TestStore, now: OffsetDateTime) -> Vec<ObjectDeletion> {
    store.bodies.deletions_due(now, 100).await.expect("the deletions are readable")
}

fn in_object(object_key: &str) -> Option<StoredBody> {
    Some(StoredBody::InObjectStorage { object_key: object_key.to_owned() })
}

fn deletion(kind: BodyKind, object_key: &str) -> ObjectDeletion {
    ObjectDeletion { kind, object_key: object_key.to_owned(), attempts: 0 }
}

on_full_stores! {
    async fn a_body_stays_in_the_database_until_its_move_is_complete(store) {
        for kind in EVERY_KIND {
            assert!(to_move(&store, kind).await.is_empty(), "{kind:?}");
            let (reference, raw) = keep_body(&store, kind).await;
            assert_eq!(reference.kind(), kind);
            let expected = BodyToMove { reference, tenant_id: TENANT_A, raw: raw.clone() };
            assert_eq!(to_move(&store, kind).await, [expected]);
            assert_eq!(read_body(&store, reference).await, Some(StoredBody::Inline(raw)));

            assert!(complete_move(&store, reference, "bodies/1").await, "{kind:?}");
            assert_eq!(read_body(&store, reference).await, in_object("bodies/1"));
            assert!(!complete_move(&store, reference, "bodies/2").await, "{kind:?} moved twice");
            assert_eq!(read_body(&store, reference).await, in_object("bodies/1"));
            assert!(to_move(&store, kind).await.is_empty(), "{kind:?}");
        }
    }

    async fn a_body_that_went_during_its_move_stays_gone(store) {
        for kind in EVERY_KIND {
            let (reference, _) = keep_body(&store, kind).await;
            remove_body(&store, reference).await;
            assert!(!complete_move(&store, reference, "bodies/late").await, "{kind:?}");
            assert!(due(&store, store.now() + 30 * DAY).await.is_empty(), "{kind:?} had no object");
            let unknown = store.bodies.unknown_objects(kind, &["bodies/late".to_owned()]).await;
            assert_eq!(unknown.expect("the keys are answered"), ["bodies/late"], "{kind:?}");
        }
    }

    async fn the_object_of_a_removed_body_is_deleted_after_the_delay(store) {
        for kind in EVERY_KIND {
            let (reference, _) = keep_body(&store, kind).await;
            let object_key = format!("bodies/{kind:?}");
            complete_move(&store, reference, &object_key).await;
            remove_body(&store, reference).await;
            let delete_at = store.now() + 14 * DAY;
            assert!(due(&store, delete_at - MINUTE).await.is_empty(), "{kind:?}");
            let waiting = only(due(&store, delete_at).await);
            assert_eq!(waiting, deletion(kind, &object_key));

            store.bodies.postpone_deletion(&waiting, delete_at + HOUR).await.expect("the deletion waits");
            assert!(due(&store, delete_at).await.is_empty(), "{kind:?}");
            let again = only(due(&store, delete_at + HOUR).await);
            assert_eq!(again, ObjectDeletion { attempts: 1, ..waiting });
            store.bodies.finish_deletion(&again).await.expect("the deletion is finished");
            assert!(due(&store, delete_at + 30 * DAY).await.is_empty(), "{kind:?}");
        }
    }

    async fn an_object_is_known_while_it_is_used_or_waits_for_its_deletion(store) {
        for kind in EVERY_KIND {
            let (used, _) = keep_body(&store, kind).await;
            complete_move(&store, used, "bodies/used").await;
            let unknown = async |keys: &[&str]| -> Vec<String> {
                let keys: Vec<String> = keys.iter().map(|key| (*key).to_owned()).collect();
                store.bodies.unknown_objects(kind, &keys).await.expect("the keys are answered")
            };
            assert_eq!(unknown(&["bodies/used", "bodies/left"]).await, ["bodies/left"], "{kind:?}");
            remove_body(&store, used).await;
            assert!(unknown(&["bodies/used"]).await.is_empty(), "{kind:?}");
            let waiting = only(due(&store, store.now() + 14 * DAY).await);
            store.bodies.finish_deletion(&waiting).await.expect("the deletion is finished");
            assert_eq!(unknown(&["bodies/used"]).await, ["bodies/used"], "{kind:?}");
            assert!(unknown(&[]).await.is_empty(), "{kind:?}");
        }

        let many: Vec<String> = (0..600).map(|number| format!("bodies/{number}")).collect();
        assert_eq!(store.bodies.unknown_objects(BodyKind::Mail, &many).await.expect("answered"), many);
    }

    async fn objects_nothing_uses_are_deleted_later_and_scheduled_only_once(store) {
        let left: Vec<String> = (0..600).map(|number| format!("bodies/{number}")).collect();
        for kind in EVERY_KIND {
            let delete_at = store.now() + 14 * DAY;
            store.bodies.delete_later(kind, &left, delete_at).await.expect("the deletions are saved");
            store.bodies.delete_later(kind, &left[..1], store.now()).await.expect("the deletion is known");
            assert!(store.bodies.unknown_objects(kind, &left).await.expect("answered").is_empty(), "{kind:?}");
            assert!(due(&store, delete_at - MINUTE).await.is_empty(), "{kind:?}");
            let waiting = store.bodies.deletions_due(delete_at, 1000).await.expect("the deletions are readable");
            assert_eq!(waiting.len(), left.len(), "{kind:?}");
            for deletion in waiting {
                store.bodies.finish_deletion(&deletion).await.expect("the deletion is finished");
            }

            store.bodies.delete_later(kind, &[], delete_at).await.expect("nothing to do");
        }
    }

    async fn moves_and_deletions_are_handed_out_oldest_first_up_to_a_limit(store) {
        for kind in EVERY_KIND {
            let mut references = Vec::new();
            for _ in 0..3 {
                store.clock.advance(MINUTE);
                references.push(keep_body(&store, kind).await.0);
            }

            let first = store.bodies.bodies_to_move(kind, 2).await.expect("the bodies are readable");
            assert_eq!(first.iter().map(|body| body.reference).collect::<Vec<_>>(), references[..2], "{kind:?}");
            for (number, reference) in references.iter().enumerate() {
                assert!(complete_move(&store, *reference, &format!("{kind:?}/{number}")).await);
            }

            for reference in references {
                remove_body(&store, reference).await;
            }
        }

        let later = store.now() + 30 * DAY;
        let all = due(&store, later).await;
        assert_eq!(all.len(), 9);
        let some = store.bodies.deletions_due(later, 4).await.expect("the deletions are readable");
        assert_eq!(some, all[..4]);
    }
}

on_every_store! {
    async fn a_mail_message_may_arrive_with_its_body_already_stored_as_an_object(store) {
        let mailbox = TestMailbox::create(&store).await;
        let object_key = Some("mail/1".to_owned());
        let message = mailbox.add(NewMailMessage { object_key, ..mailbox.message("Hello") }).await;
        assert_eq!(mailbox.body(message.id).await, in_object("mail/1"));
        assert!(to_move(&store, BodyKind::Mail).await.is_empty());
    }

    async fn copies_of_a_message_share_its_object(store) {
        let mailbox = TestMailbox::create(&store).await;
        let object_key = Some("mail/shared".to_owned());
        let message = mailbox.add(NewMailMessage { object_key, ..mailbox.message("Hello") }).await;
        let archive = mailbox.folder(MailFolderRole::Archive).await.id;
        let copied = store.mail.copy(mailbox.id, &[message.id], archive, None, store.now()).await.expect("copied");
        let copy = only(copied.changed).message.id;
        let later = store.now() + 30 * DAY;
        mailbox.delete(&[message.id]).await;
        assert!(due(&store, later).await.is_empty());
        assert_eq!(mailbox.body(copy).await, in_object("mail/shared"));
        mailbox.delete(&[copy]).await;
        assert_eq!(due(&store, later).await, [deletion(BodyKind::Mail, "mail/shared")]);
    }

    async fn every_way_a_mail_body_goes_schedules_its_object(store) {
        let mailbox = TestMailbox::create(&store).await;
        let with_object = |name: &str| NewMailMessage {
            object_key: Some(format!("mail/{name}")),
            ..mailbox.message(name)
        };
        let discarded = mailbox.add(with_object("discarded")).await;
        mailbox.move_to(&[discarded.id], MailFolderRole::Trash).await;
        let draft = NewMailMessage {
            flags: MailFlags::DRAFT,
            ..with_object("draft")
        };
        let draft = mailbox.add(draft).await;
        let replacement = store.mail.replace_draft(Some(draft.id), mailbox.message("New"), store.now()).await;
        replacement.expect("the draft is replaced");
        store.clock.advance(31 * DAY);
        store.maintain().await;
        mailbox.add(with_object("purged")).await;
        while !store.mail.purge_mailbox_step(mailbox.id, store.now()).await.expect("the step is done") {}
        let scheduled = due(&store, store.now() + 30 * DAY).await;
        let keys = sorted(scheduled.into_iter().map(|deletion| deletion.object_key));
        assert_eq!(keys, ["mail/discarded", "mail/draft", "mail/purged"]);
    }

    async fn expired_inbound_mail_schedules_its_object(store) {
        let (reference, _) = keep_body(&store, BodyKind::Inbound).await;
        complete_move(&store, reference, "inbound/1").await;
        store.clock.advance(8 * DAY);
        store.maintain().await;
        assert_eq!(read_body(&store, reference).await, None);
        let scheduled = due(&store, store.now() + 14 * DAY).await;
        assert_eq!(scheduled, [deletion(BodyKind::Inbound, "inbound/1")]);
    }

    async fn nothing_moves_or_goes_while_the_store_is_fenced(store) {
        let (moved, _) = keep_body(&store, BodyKind::Inbound).await;
        complete_move(&store, moved, "inbound/1").await;
        remove_body(&store, moved).await;
        let (waiting, _) = keep_body(&store, BodyKind::Mail).await;
        let fenced = SwitchState {
            switch_id: Uuid::from_u128(9),
            role: SwitchRole::Source,
            stage: SwitchStage::Fenced,
            updated_at: store.now(),
            detail: None,
        };
        store.transfer.set_state(&fenced).await.expect("the state is saved");
        let later = store.now() + 30 * DAY;
        assert!(to_move(&store, BodyKind::Mail).await.is_empty());
        assert!(due(&store, later).await.is_empty());
        assert!(store.bodies.complete_move(waiting, "mail/1").await.is_err());
        store.transfer.clear_state().await.expect("the state is cleared");
        assert_eq!(to_move(&store, BodyKind::Mail).await.len(), 1);
        assert_eq!(due(&store, later).await.len(), 1);
    }

    async fn an_unknown_body_cannot_be_moved(store) {
        let id = ids::new_id();
        for reference in
            [BodyReference::Inbound { message_id: id }, BodyReference::Mail { mailbox_id: id, body_id: id }]
        {
            assert!(!complete_move(&store, reference, "bodies/1").await);
        }
    }
}
