use eggmail_storage::options::StorageOptions;
use eggmail_storage::records::{InboundActionKind, InboundMessageQuery, MessageQuery};
use eggmail_storage::{Storage, StorageEnvironment};
use uuid::Uuid;

use crate::harness::{MINUTE, START, TENANT_A, TestStore};
use crate::inbound::{add_receiving_domain, inbound};

const MESSAGES: u32 = 60;
const PAGE: usize = 7;

async fn sqlite_beside(store: &TestStore) -> Storage {
    let clock = store.clock.clone();
    let environment = StorageEnvironment { clock, ..StorageEnvironment::default() };
    Storage::open_in_memory(StorageOptions::default(), environment).await.expect("a SQLite store opens")
}

async fn sent_page(storage: &Storage, cursor: Option<String>) -> (Vec<Uuid>, Option<String>) {
    let query = MessageQuery { tenant_id: Some(TENANT_A), limit: PAGE, cursor, ..MessageQuery::default() };
    let page = storage.history.search(&query).await.expect("the history is readable");
    (page.items.iter().map(|message| message.message_id).collect(), page.next_cursor)
}

async fn received_page(storage: &Storage, cursor: Option<String>) -> (Vec<Uuid>, Option<String>) {
    let query = InboundMessageQuery { limit: PAGE, cursor, ..InboundMessageQuery::of_tenant(TENANT_A) };
    let page = storage.inbound.search(&query).await.expect("the inbox is readable");
    (page.items.iter().map(|message| message.id).collect(), page.next_cursor)
}

macro_rules! assert_same_pages {
    ($page:ident, $postgres:expr, $sqlite:expr) => {{
        let (mut cursor, mut listed) = (None, Vec::new());
        loop {
            let (ids, next) = $page($postgres, cursor.clone()).await;
            assert_eq!($page($sqlite, cursor).await, (ids.clone(), next.clone()));
            listed.extend(ids);
            cursor = next;
            if cursor.is_none() {
                break;
            }
        }

        listed
    }};
}

on_postgres_store! {
    async fn a_cursor_of_one_backend_continues_on_the_other(store) {
        let sqlite = sqlite_beside(&store).await;
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let tenants = store.config.tenants().await.expect("the tenants are readable");
        for tenant in tenants.iter().filter(|tenant| tenant.id == TENANT_A) {
            sqlite.config.upsert_tenant(tenant).await.expect("the tenant is saved");
        }

        sqlite.config.upsert_domain(&domain).await.expect("the domain is saved");
        let (mut sent, mut received) = (Vec::new(), Vec::new());
        for number in 0..MESSAGES {
            let at = START - number / 3 * MINUTE;
            let message = store.message_at(at, &["a@example.org"]);
            sent.push(message.message_id);
            sqlite.queue.accept(message.clone()).await.expect("SQLite accepts the message");
            store.accept(message).await;
            let draft = inbound(&store, &domain, InboundActionKind::Store, at);
            received.push(draft.id);
            sqlite.inbound.accept(vec![draft.clone()]).await.expect("SQLite accepts the message");
            store.inbound.accept(vec![draft]).await.expect("PostgreSQL accepts the message");
        }

        let mut listed = assert_same_pages!(sent_page, &store.storage, &sqlite);
        listed.sort_unstable();
        sent.sort_unstable();
        assert_eq!(listed, sent);
        let mut listed = assert_same_pages!(received_page, &store.storage, &sqlite);
        listed.sort_unstable();
        received.sort_unstable();
        assert_eq!(listed, received);
        sqlite.close().await;
    }
}
