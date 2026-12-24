use std::path::PathBuf;
use std::slice;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::ids;
use eggmail_http_client::{HttpClient, HttpClientOptions};
use eggmail_observability::health::HealthCheck as _;
use eggmail_server::object_storage::cache::ObjectCache;
use eggmail_server::object_storage::health::ObjectStorageCheck;
use eggmail_server::object_storage::upkeep::ObjectUpkeep;
use eggmail_server::object_storage::{ObjectStorage, ObjectStorageServices};
use eggmail_server::settings::object_storage::ObjectStorageSettings;
use eggmail_server::stored_bodies::{BodyUnavailable, StoredBodies};
use eggmail_storage::records::{
    BodyKind, BodyReference, InboundActionKind, InboundActionState, InboundMessage, StoredBody,
};
use eggmail_testkit::{FakeBucket, PlainSecrets};
use rustls::RootCertStore;
use tempfile::TempDir;
use time::OffsetDateTime;

use crate::action_rig::{ActionRig, Inbox, eventually, simple_message};
use crate::inbound_rig::{SENDER, SUPPORT, mail};
use crate::runtime_rig::World;
use crate::settings_rig::{names_a_problem, valid};
use crate::stores::{DAY, HOUR, MINUTE, SECOND, TestStore, only};

const MARKER: &str = "mail/test/eggmail-installation.json";
const LEFTOVER: &str = "mail/test/inbound/leftover";
const JUST_UPLOADED: &str = "mail/test/inbound/uploaded-just-now";
const A_YEAR: Duration = Duration::from_hours(365 * 24);

fn settings_of(bucket: &FakeBucket) -> ObjectStorageSettings {
    let endpoint = bucket.endpoint();
    let values = [
        ("ObjectStorage:Endpoint", endpoint.as_str()),
        ("ObjectStorage:Bucket", FakeBucket::NAME),
        ("ObjectStorage:AccessKeyId", "test-access-key"),
        ("ObjectStorage:SecretAccessKey", "test-secret-key"),
        ("ObjectStorage:Prefix", "mail/test"),
    ];
    valid(&values).object_storage
}

struct Replica {
    objects: Arc<ObjectStorage>,
    upkeep: ObjectUpkeep,
    bodies: StoredBodies,
}

impl Replica {
    async fn start(store: &TestStore, bucket: &FakeBucket, name: &str) -> Self {
        let http = HttpClient::start(RootCertStore::empty(), HttpClientOptions::default());
        let services = ObjectStorageServices {
            http: http.expect("an HTTP client"),
            config: store.config.clone(),
            secrets: Arc::new(PlainSecrets),
            clock: store.clock.clone(),
            log: store.log.clone(),
            data_directory: store.directory().join(name),
        };
        let objects = ObjectStorage::open(&settings_of(bucket), services).await.expect("the object storage opens");
        let objects = Arc::new(objects.expect("the object storage is configured"));
        let (clock, log) = (store.clock.clone(), store.log.clone());
        let upkeep = ObjectUpkeep::new(Arc::clone(&objects), Arc::clone(&store.storage), clock, log);
        let bodies = StoredBodies::new(Some(Arc::clone(&objects)));
        Self { objects, upkeep, bodies }
    }

    async fn work(&self) {
        while self.upkeep.run_once().await {}
    }

    async fn health_codes(&self) -> Vec<String> {
        let report = ObjectStorageCheck(Arc::clone(&self.objects)).check().await.expect("the check works");
        assert!(report.is_ready);
        report.warnings.into_iter().map(|warning| warning.code).collect()
    }
}

struct ObjectRig {
    inbox: Inbox,
    bucket: FakeBucket,
    replica: Replica,
}

impl ObjectRig {
    async fn start(store: TestStore) -> Self {
        let bucket = FakeBucket::start(store.clock.clone()).await;
        let replica = Replica::start(&store, &bucket, "first").await;
        Self { inbox: Inbox::open(store, InboundActionKind::Store).await, bucket, replica }
    }

    fn store(&self) -> &TestStore {
        &self.inbox.store
    }

    async fn receive(&self, text: &str) -> InboundMessage {
        self.inbox.receive(text).await
    }

    async fn stored(&self, message: &InboundMessage) -> StoredBody {
        let stored = self.store().inbound.raw(message.tenant_id, message.id).await;
        stored.expect("the body is readable").expect("the body is kept")
    }

    async fn object_of(&self, message: &InboundMessage) -> String {
        match self.stored(message).await {
            StoredBody::InObjectStorage { object_key } => object_key,
            StoredBody::Inline(_) => panic!("the body is still in the database"),
        }
    }

    async fn read_by(&self, replica: &Replica, message: &InboundMessage) -> Result<Bytes, BodyUnavailable> {
        replica.bodies.read(self.stored(message).await).await
    }

    async fn moved(&self, text: &str) -> (InboundMessage, String) {
        let message = self.receive(text).await;
        self.replica.work().await;
        let object_key = self.object_of(&message).await;
        (message, object_key)
    }

    fn bodies_in_bucket(&self) -> Vec<String> {
        let mut keys = self.bucket.keys();
        keys.retain(|key| key != MARKER);
        keys
    }

    fn cached_files(&self) -> Vec<PathBuf> {
        let folder = self.store().directory().join("first").join("object-cache");
        let files = std::fs::read_dir(folder).expect("the cache has a folder");
        files.map(|file| file.expect("a readable folder").path()).collect()
    }
}

on_both_stores! {
    async fn a_body_moves_to_the_bucket_encrypted_and_reads_the_same(store) {
        let rig = ObjectRig::start(store).await;
        let message = rig.receive("Subject: Hi\r\n\r\nA private text\r\n").await;
        assert!(matches!(rig.stored(&message).await, StoredBody::Inline(_)));
        rig.replica.work().await;
        let object_key = rig.object_of(&message).await;
        let folder = format!("mail/test/inbound/{}/2026/10/", ids::compact(message.tenant_id));
        assert!(object_key.starts_with(&folder), "{object_key}");
        assert_eq!(rig.bodies_in_bucket(), slice::from_ref(&object_key));
        let sealed = rig.bucket.content_of(&object_key).expect("the object is stored");
        assert!(!sealed.windows(7).any(|part| part == b"private"));
        let read = rig.read_by(&rig.replica, &message).await.expect("the body is read");
        assert_eq!(read, "Subject: Hi\r\n\r\nA private text\r\n");
        assert!(rig.replica.health_codes().await.is_empty());
    }

    async fn many_bodies_move_in_one_run(store) {
        let rig = ObjectRig::start(store).await;
        let mut messages = Vec::new();
        for number in 0..20 {
            messages.push(rig.receive(&format!("Subject: {number}\r\n\r\n{number}\r\n")).await);
        }

        rig.replica.work().await;
        assert_eq!(rig.bodies_in_bucket().len(), messages.len());
        for (number, message) in messages.iter().enumerate() {
            let read = rig.read_by(&rig.replica, message).await.expect("the body is read");
            assert_eq!(read, format!("Subject: {number}\r\n\r\n{number}\r\n"));
        }
    }

    async fn bodies_wait_in_the_database_while_the_bucket_refuses_them(store) {
        let rig = ObjectRig::start(store).await;
        rig.bucket.refuse_everything(403, "AccessDenied");
        let message = rig.receive("waits").await;
        rig.replica.work().await;
        assert_eq!(rig.stored(&message).await, StoredBody::Inline("waits".into()));
        assert_eq!(rig.replica.health_codes().await, ["object_storage_unavailable"]);
        let problem = rig.replica.objects.problem().expect("the problem is known");
        assert!(problem.contains("AccessDenied"), "{problem}");

        rig.bucket.work_again();
        rig.replica.work().await;
        assert!(matches!(rig.stored(&message).await, StoredBody::Inline(_)), "tried again too soon");
        rig.store().clock.advance(MINUTE);
        rig.replica.work().await;
        rig.object_of(&message).await;
        assert!(rig.replica.health_codes().await.is_empty());
        let logged = rig.store().logged();
        let about_storage: Vec<_> = logged.iter().filter(|line| line.contains(" object storage: ")).collect();
        assert_eq!(about_storage.len(), 2, "{about_storage:?}");
        assert!(about_storage[0].starts_with("Warning object storage: message bodies stay in the database"));
        assert_eq!(about_storage[1], "Information object storage: it works again");
    }

    async fn an_upload_that_fails_after_the_check_pauses_the_moves(store) {
        let rig = ObjectRig::start(store).await;
        rig.replica.work().await;
        rig.bucket.refuse_everything(403, "AccessDenied");
        let message = rig.receive("waits").await;
        rig.replica.work().await;
        assert!(!rig.replica.objects.takes_objects());
        assert_eq!(rig.replica.health_codes().await, ["object_storage_unavailable"]);
        rig.bucket.work_again();
        rig.store().clock.advance(31 * SECOND);
        rig.replica.work().await;
        rig.object_of(&message).await;
        assert!(rig.replica.objects.takes_objects() && rig.replica.health_codes().await.is_empty());
    }

    async fn a_missing_object_differs_from_a_bucket_that_does_not_answer(store) {
        let rig = ObjectRig::start(store).await;
        let (message, object_key) = rig.moved("Hello").await;
        rig.bucket.refuse_everything(403, "AccessDenied");
        assert_eq!(rig.read_by(&rig.replica, &message).await, Err(BodyUnavailable::Unreachable));
        let without_storage = StoredBodies::default().read(rig.stored(&message).await).await;
        assert_eq!(without_storage, Err(BodyUnavailable::Unreachable));
        rig.bucket.work_again();
        let sealed = rig.bucket.content_of(&object_key).expect("the object is stored");
        rig.bucket.insert(&object_key, &sealed[..sealed.len() - 1]);
        assert_eq!(rig.read_by(&rig.replica, &message).await, Err(BodyUnavailable::Missing));
        rig.bucket.remove(&object_key);
        assert_eq!(rig.read_by(&rig.replica, &message).await, Err(BodyUnavailable::Missing));
        rig.bucket.insert(&object_key, &sealed);
        assert_eq!(rig.read_by(&rig.replica, &message).await.expect("the body is read"), "Hello");
    }

    async fn an_object_cannot_stand_in_for_another(store) {
        let rig = ObjectRig::start(store).await;
        let (first, first_key) = rig.moved("first").await;
        let (_, second_key) = rig.moved("second").await;
        let other = rig.bucket.content_of(&second_key).expect("the object is stored");
        rig.bucket.insert(&first_key, &other);
        assert_eq!(rig.read_by(&rig.replica, &first).await, Err(BodyUnavailable::Missing));
    }

    async fn the_object_of_a_deleted_message_goes_after_the_delay(store) {
        let rig = ObjectRig::start(store).await;
        let (message, object_key) = rig.moved("Hello").await;
        let deleted = rig.store().inbound.delete(message.tenant_id, message.id).await;
        assert!(deleted.expect("the message is deleted"));
        rig.store().clock.advance(13 * DAY);
        rig.replica.work().await;
        assert_eq!(rig.bodies_in_bucket(), [object_key]);
        rig.store().clock.advance(DAY);
        rig.replica.work().await;
        assert!(rig.bodies_in_bucket().is_empty());
        let left = rig.store().bodies.deletions_due(rig.store().now() + A_YEAR, 10).await;
        assert!(left.expect("the deletions are readable").is_empty());
    }

    async fn a_deletion_the_bucket_refuses_is_tried_again_later(store) {
        let rig = ObjectRig::start(store).await;
        let (message, _) = rig.moved("Hello").await;
        rig.store().inbound.delete(message.tenant_id, message.id).await.expect("the message is deleted");
        rig.store().clock.advance(14 * DAY);
        rig.replica.objects.check_when_due().await;
        rig.bucket.refuse_everything(403, "AccessDenied");
        rig.replica.work().await;
        let at = rig.store().now();
        let due = async |at: OffsetDateTime| {
            rig.store().bodies.deletions_due(at, 10).await.expect("the deletions are readable")
        };
        assert!(due(at + 4 * MINUTE).await.is_empty());
        assert_eq!(only(due(at + 5 * MINUTE).await).attempts, 1);
        rig.bucket.work_again();
        rig.store().clock.advance(5 * MINUTE);
        rig.replica.work().await;
        assert!(rig.bodies_in_bucket().is_empty());
    }

    async fn objects_nothing_uses_are_found_and_deleted_after_the_delay(store) {
        let rig = ObjectRig::start(store).await;
        let (_, used) = rig.moved("used").await;
        rig.bucket.limit_pages_to(2);
        for number in 0..5 {
            rig.bucket.insert(&format!("{LEFTOVER}-{number}"), b"left by a crash");
        }

        rig.store().clock.advance(47 * HOUR);
        rig.bucket.insert(JUST_UPLOADED, b"its row is being written");
        rig.replica.work().await;
        assert_eq!(rig.bodies_in_bucket().len(), 7);
        rig.store().clock.advance(24 * HOUR);
        rig.replica.work().await;
        let logged = rig.store().logged().into_iter().filter(|line| line.contains("that nothing uses")).count();
        assert!(logged >= 2, "every page is looked through");
        assert_eq!(rig.bodies_in_bucket().len(), 7, "they wait for the delay");
        rig.store().clock.advance(14 * DAY);
        rig.replica.work().await;
        assert_eq!(rig.bodies_in_bucket(), [used.as_str(), JUST_UPLOADED]);
    }

    async fn a_bucket_of_another_installation_is_read_but_never_changed(store) {
        let rig = ObjectRig::start(store).await;
        let (moved, object_key) = rig.moved("moved").await;
        let foreign = br#"{"installationId":"somebody-else"}"#;
        rig.bucket.insert(MARKER, foreign);
        rig.bucket.insert(LEFTOVER, b"of the other installation");
        rig.store().inbound.delete(moved.tenant_id, moved.id).await.expect("the message is deleted");
        let kept = rig.receive("stays here").await;
        rig.store().clock.advance(20 * DAY);
        rig.replica.work().await;
        assert_eq!(rig.replica.health_codes().await, ["object_storage_foreign"]);
        assert!(matches!(rig.stored(&kept).await, StoredBody::Inline(_)));
        assert_eq!(rig.bucket.content_of(MARKER).expect("the marker stays"), foreign);
        assert!(rig.bucket.content_of(&object_key).is_some() && rig.bucket.content_of(LEFTOVER).is_some());
        let read = rig.replica.bodies.read(StoredBody::InObjectStorage { object_key }).await;
        assert_eq!(read.expect("the body is read"), "moved");
        let kept_out = rig.replica.objects.store_in_time(BodyKind::Mail, kept.tenant_id, b"new").await;
        assert_eq!(kept_out, None);
    }

    async fn replicas_and_restarts_share_the_bucket_and_its_keys(store) {
        let rig = ObjectRig::start(store).await;
        let (old, _) = rig.moved("old key").await;
        let second = Replica::start(rig.store(), &rig.bucket, "second").await;
        assert_eq!(rig.read_by(&second, &old).await.expect("the body is read"), "old key");
        rig.store().clock.advance(A_YEAR);
        let new = rig.receive("new key").await;
        second.work().await;
        let keys = rig.store().config.object_encryption_keys().await.expect("the keys are readable");
        assert_eq!(keys.iter().map(|key| key.key_id).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(rig.read_by(&rig.replica, &new).await.expect("the new key is loaded"), "new key");
        assert_eq!(rig.read_by(&second, &old).await.expect("the old key is kept"), "old key");
        rig.store().clock.advance(3 * MINUTE);
        rig.replica.work().await;
        let keys = rig.store().config.object_encryption_keys().await.expect("the keys are readable");
        assert_eq!(keys.len(), 2, "one replica made the new key for all");
        assert!(rig.replica.health_codes().await.is_empty() && second.health_codes().await.is_empty());
    }

    async fn only_one_replica_moves_bodies_at_a_time(store) {
        let rig = ObjectRig::start(store).await;
        let second = Replica::start(rig.store(), &rig.bucket, "second").await;
        rig.replica.work().await;
        let message = rig.receive("Hello").await;
        second.work().await;
        assert!(matches!(rig.stored(&message).await, StoredBody::Inline(_)));
        rig.store().clock.advance(3 * MINUTE);
        second.work().await;
        rig.object_of(&message).await;
    }

    async fn a_body_is_read_from_the_disk_the_second_time(store) {
        let rig = ObjectRig::start(store).await;
        let (message, _) = rig.moved("Hello").await;
        rig.read_by(&rig.replica, &message).await.expect("the body is read");
        let calls = rig.bucket.server.call_count();
        assert_eq!(rig.read_by(&rig.replica, &message).await.expect("the body is read"), "Hello");
        assert_eq!(rig.bucket.server.call_count(), calls);
        let cached = only(rig.cached_files());
        let sealed = std::fs::read(&cached).expect("the file is readable");
        assert!(!sealed.windows(5).any(|part| part == b"Hello"), "the cache is encrypted too");
        std::fs::write(&cached, b"cut short by a crash").expect("the file can be written");
        assert_eq!(rig.read_by(&rig.replica, &message).await.expect("the body is read again"), "Hello");
        assert_eq!(rig.bucket.server.call_count(), calls + 1);
        assert_eq!(std::fs::read(&cached).expect("the file is readable"), sealed);
    }

    async fn new_mail_goes_to_the_bucket_at_once_when_it_can(store) {
        let rig = ObjectRig::start(store).await;
        let tenant_id = rig.inbox.tenant.id;
        let objects = &rig.replica.objects;
        assert_eq!(objects.store_in_time(BodyKind::Mail, tenant_id, b"too early").await, None);
        objects.check_when_due().await;
        let object_key = objects.store_in_time(BodyKind::Mail, tenant_id, b"in time").await.expect("an object");
        assert!(object_key.starts_with("mail/test/mail/"), "{object_key}");
        let calls = rig.bucket.server.call_count();
        assert_eq!(objects.read(&object_key).await.expect("the body is read"), "in time");
        assert_eq!(rig.bucket.server.call_count(), calls, "new mail is in the disk cache");
        rig.bucket.refuse_everything(403, "AccessDenied");
        assert_eq!(objects.store_in_time(BodyKind::Mail, tenant_id, b"refused").await, None);
        let calls = rig.bucket.server.call_count();
        assert_eq!(objects.store_in_time(BodyKind::Mail, tenant_id, b"not tried").await, None);
        assert_eq!(rig.bucket.server.call_count(), calls);
    }

    async fn an_action_waits_for_the_object_storage(store) {
        let rig = ActionRig::start(store).await;
        let message = rig.receive(simple_message()).await;
        let reference = BodyReference::Inbound { message_id: message.id };
        assert!(rig.store.bodies.complete_move(reference, "inbound/1").await.expect("the move is answered"));
        assert_eq!(rig.run_due().await, 1);
        let waiting = rig.message(message.id).await;
        let found = (waiting.action_state, waiting.action_last_error.as_deref());
        assert_eq!(found, (InboundActionState::Pending, Some("object_storage_unreachable")));
        assert_eq!(rig.receiver.call_count(), 0);
    }

    async fn the_running_server_moves_bodies_by_itself(store) {
        let bucket = FakeBucket::start(store.clock.clone()).await;
        let endpoint = bucket.endpoint();
        let world = World::receiving(store).await.storing_everything().await.with_settings(&[
            ("ObjectStorage:Endpoint", &endpoint),
            ("ObjectStorage:Bucket", FakeBucket::NAME),
            ("ObjectStorage:AccessKeyId", "test-access-key"),
            ("ObjectStorage:SecretAccessKey", "test-secret-key"),
        ]);
        let rig = world.start().await;
        assert_eq!(rig.receive(SENDER, SUPPORT, &mail()).await.code(), 250);
        let rig = rig.restart().await;
        rig.pass(3 * MINUTE);
        let message = rig.only_received().await;
        eventually("the body is in the bucket", async || {
            let stored = rig.inbound.raw(message.tenant_id, message.id).await.expect("the body is readable");
            matches!(stored, Some(StoredBody::InObjectStorage { .. }))
        })
        .await;
        let stored = rig.inbound.raw(message.tenant_id, message.id).await.expect("the body is readable");
        let Some(StoredBody::InObjectStorage { object_key }) = stored else {
            panic!("the body left the bucket");
        };
        assert!(bucket.keys().contains(&object_key), "{object_key}");
        rig.stop().await;
    }
}

#[test]
fn object_storage_is_off_until_it_has_an_address() {
    let settings = valid(&[]).object_storage;
    assert!(!settings.is_enabled());
    assert_eq!((settings.region.as_str(), settings.prefix.as_str()), ("auto", ""));
    assert_eq!((settings.has_bucket_in_path, settings.cache_bytes), (true, 1 << 30));
}

#[test]
fn incomplete_object_storage_settings_stop_the_start() {
    let complete = [
        ("ObjectStorage:Endpoint", "https://account.r2.example"),
        ("ObjectStorage:Bucket", "mail-bodies"),
        ("ObjectStorage:AccessKeyId", "key"),
        ("ObjectStorage:SecretAccessKey", "secret"),
    ];
    assert!(valid(&complete).object_storage.is_enabled());
    for (key, _) in complete {
        let without: Vec<_> = complete.iter().copied().filter(|(name, _)| *name != key).collect();
        names_a_problem(&without, key);
    }

    for (key, value) in [
        ("ObjectStorage:Endpoint", "account.r2.example"),
        ("ObjectStorage:Endpoint", "https://user:secret@account.r2.example"),
        ("ObjectStorage:Endpoint", "https://account.r2.example/?x=1"),
        ("ObjectStorage:Bucket", "a/b"),
        ("ObjectStorage:Bucket", "ab"),
        ("ObjectStorage:Region", "eu/central"),
        ("ObjectStorage:Prefix", "/mail"),
        ("ObjectStorage:Prefix", "mail//test"),
        ("ObjectStorage:Prefix", "mail/../other"),
        ("ObjectStorage:Prefix", "thư"),
        ("ObjectStorage:SecretAccessKeyFile", "/run/secrets/key"),
    ] {
        let mut changed: Vec<_> = complete.iter().copied().filter(|(name, _)| *name != key).collect();
        changed.push((key, value));
        names_a_problem(&changed, key);
    }
}

#[test]
fn the_secret_key_may_come_from_a_file() {
    let folder = TempDir::new().expect("a temporary folder");
    let file = folder.path().join("key");
    std::fs::write(&file, "from-a-file\n").expect("a file can be written");
    let path = file.display().to_string();
    let of_file = |path: &str| {
        let values = [
            ("ObjectStorage:Endpoint", "https://account.r2.example"),
            ("ObjectStorage:Bucket", "mail-bodies"),
            ("ObjectStorage:AccessKeyId", "key"),
            ("ObjectStorage:SecretAccessKeyFile", path),
        ];
        valid(&values).object_storage.credentials()
    };
    let credentials = of_file(&path).unwrap_or_else(|problem| panic!("{problem}"));
    assert_eq!(credentials.secret_access_key.as_str(), "from-a-file");
    std::fs::write(&file, " ").expect("a file can be written");
    assert!(of_file(&path).is_err());
    assert!(of_file("/nowhere/key").is_err());
}

#[tokio::test]
async fn the_disk_cache_keeps_what_was_used_last_within_its_size() {
    let folder = TempDir::new().expect("a temporary folder");
    let open = || ObjectCache::open(folder.path().join("cache"), 1000).expect("the cache opens");
    let cache = open();
    let content = |number: u8| Bytes::from(vec![number; 100]);
    for number in 0..10 {
        cache.put(&number.to_string(), content(number)).await;
    }

    assert_eq!(cache.size(), 1000);
    assert_eq!(cache.get("0").await, Some(content(0)));
    cache.put("10", content(10)).await;
    assert_eq!(cache.size(), 1000);
    assert_eq!(cache.get("0").await, Some(content(0)), "it was used a moment ago");
    assert_eq!(cache.get("1").await, None, "it was used longest ago");
    cache.put("large", Bytes::from(vec![0; 126])).await;
    assert_eq!(cache.get("large").await, None, "one file takes at most an eighth");
    cache.remove("2").await;
    assert_eq!((cache.get("2").await, cache.size()), (None, 900));

    std::fs::write(folder.path().join("cache").join("0123.partial"), "unfinished").expect("a file can be written");
    let reopened = open();
    assert_eq!(reopened.size(), 900);
    assert_eq!(reopened.get("10").await, Some(content(10)));
    assert!(!folder.path().join("cache").join("0123.partial").exists());
}
