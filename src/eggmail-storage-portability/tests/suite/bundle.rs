use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use eggmail_storage_portability::bundle::{
    BundleHistory, BundleKeys, BundleReader, BundleSecrets, BundleSource, BundleWriter, FORMAT_VERSION, FileKind,
    MANIFEST_NAME, Manifest, NewFile, body_pack, check_format_version,
};
use eggmail_storage_portability::{ErrorKind, SwitchMode};
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

use crate::rig::{PASSPHRASE, assert_fails};

const ROWS: &str = "config/tenant.00001.ndjson";
const BODIES: &str = "queue/message_spool.00001.bodies";

fn folder() -> TempDir {
    TempDir::new().expect("a temporary folder")
}

fn manifest() -> Manifest {
    Manifest {
        format_version: FORMAT_VERSION.to_owned(),
        switch_id: Uuid::from_u128(0xaa),
        mode: SwitchMode::Drain,
        created_at: "2026-10-12T12:30:00.000Z".to_owned(),
        created_by: "a test".to_owned(),
        source: BundleSource { backend: "Sqlite".to_owned(), history_mode: "Full".to_owned() },
        effective_settings: BTreeMap::from([("History:Mode".to_owned(), "Full".to_owned())]),
        secrets: BundleSecrets {
            scheme: "none".to_owned(),
            iterations: 1,
            salt: String::new(),
            digest_key: String::new(),
        },
        history: BundleHistory::default(),
        tables: Vec::new(),
        files: Vec::new(),
    }
}

fn new_file(path: &str, kind: FileKind, content: &[u8]) -> NewFile {
    let (path, table) = (path.to_owned(), "a_table".to_owned());
    NewFile { path, kind, table, day: None, rows: 1, content: content.to_vec() }
}

async fn write_bundle(directory: &Path) -> BundleReader {
    let mut writer = BundleWriter::create(directory, manifest()).await.expect("the bundle is created");
    let mut pack = body_pack::BodyPack::default();
    pack.add(Some(b"Subject: x\r\n\r\nbody"));
    writer.add(new_file(ROWS, FileKind::Rows, "{\"name\":\"Ä\"}\n".as_bytes())).await.expect("the rows are written");
    writer.add(new_file(BODIES, FileKind::Bodies, &pack.into_bytes())).await.expect("the bodies are written");
    writer.save_manifest().await.expect("the manifest is written");
    open(directory).await
}

async fn open(directory: &Path) -> BundleReader {
    BundleReader::open(directory).await.expect("the bundle is readable")
}

async fn problems(directory: &Path) -> Vec<String> {
    open(directory).await.check_all().await.expect("the bundle is checked").problems
}

fn write_manifest(directory: &Path, manifest: &Value) {
    fs::write(directory.join(MANIFEST_NAME), manifest.to_string()).expect("the manifest is written");
}

#[tokio::test]
async fn files_are_written_and_read_back() {
    let folder = folder();
    let directory = folder.path().join("bundle");
    let reader = write_bundle(&directory).await;
    let check = reader.check_all().await.expect("the bundle is checked");
    assert_eq!((check.problems, check.files, check.bytes), (Vec::new(), 2, reader.manifest().bytes()));
    let rows = reader.manifest().file(ROWS).expect("the rows are listed");
    assert_eq!(reader.read(rows).await.expect("the rows are readable"), "{\"name\":\"Ä\"}\n".as_bytes());
    let bodies = reader.manifest().file(BODIES).expect("the bodies are listed");
    let bodies = reader.read(bodies).await.expect("the bodies are readable");
    assert_eq!(body_pack::read(&bodies), Ok(vec![Some(b"Subject: x\r\n\r\nbody".as_slice())]));
    assert_eq!(reader.manifest().effective_settings["History:Mode"], "Full");
    assert!(BundleReader::exists_in(&directory).await.expect("the folder is readable"));
    assert!(!BundleReader::exists_in(folder.path()).await.expect("the folder is readable"));
}

#[tokio::test]
async fn changed_missing_and_planted_files_are_found() {
    let folder = folder();
    let directory = folder.path();
    let reader = write_bundle(directory).await;
    let rows = reader.manifest().file(ROWS).expect("the rows are listed");
    let original = fs::read(directory.join(ROWS)).expect("the rows are readable");

    let mut flipped = original.clone();
    flipped[2] ^= 1;
    fs::write(directory.join(ROWS), flipped).expect("the rows are changed");
    assert_fails(reader.read(rows).await, ErrorKind::DamagedBundle, "SHA-256 differs");
    assert_fails(reader.check(rows).await, ErrorKind::DamagedBundle, "SHA-256 differs");
    fs::write(directory.join(ROWS), &original[1..]).expect("the rows are changed");
    assert_fails(reader.read(rows).await, ErrorKind::DamagedBundle, "size");

    fs::remove_file(directory.join(BODIES)).expect("the bodies are removed");
    fs::write(directory.join("queue/planted.bodies"), "x").expect("a file is planted");
    let found = problems(directory).await;
    assert_eq!(found.len(), 3, "{found:?}");
    for (path, problem) in [(ROWS, "size"), (BODIES, "missing"), ("queue/planted.bodies", "not listed")] {
        assert!(found.iter().any(|text| text.starts_with(path) && text.contains(problem)), "{path}: {found:?}");
    }
}

#[test]
fn only_bundles_of_this_format_are_read() {
    for version in ["2.0.0", "2.7.3"] {
        check_format_version(version).expect("the version is known");
    }

    for (version, problem) in [
        ("3.0.0", "newer"),
        ("1.2.0", "no longer supported"),
        ("0.9.0", "no longer supported"),
        ("nonsense", "not a valid"),
        ("2.0", "not a valid"),
        ("", "not a valid"),
    ] {
        assert_fails(check_format_version(version), ErrorKind::DamagedBundle, problem);
    }
}

#[tokio::test]
async fn unknown_members_are_ignored_and_missing_ones_are_refused() {
    let folder = folder();
    let directory = folder.path();
    assert_fails(BundleReader::open(directory).await, ErrorKind::DamagedBundle, "manifest.json is missing");
    fs::write(directory.join(MANIFEST_NAME), "{ not json").expect("the manifest is written");
    assert_fails(BundleReader::open(directory).await, ErrorKind::DamagedBundle, "not valid");
    write_manifest(directory, &json!({ "formatVersion": "3.0.0" }));
    assert_fails(BundleReader::open(directory).await, ErrorKind::DamagedBundle, "newer");

    let complete = serde_json::to_value(manifest()).expect("the manifest is written");
    let mut newer = complete.clone();
    newer["formatVersion"] = json!("2.9.0");
    newer["addedLater"] = json!({ "a": 1 });
    write_manifest(directory, &newer);
    assert_eq!(open(directory).await.manifest().format_version, "2.9.0");
    for member in complete.as_object().expect("the manifest is an object").keys() {
        let mut incomplete = complete.clone();
        incomplete.as_object_mut().expect("the manifest is an object").remove(member);
        write_manifest(directory, &incomplete);
        assert_fails(BundleReader::open(directory).await, ErrorKind::DamagedBundle, member);
    }
}

#[tokio::test]
async fn a_bundle_never_goes_into_a_folder_that_holds_something() {
    let folder = folder();
    let precious = folder.path().join("precious.txt");
    fs::write(&precious, "keep").expect("a file is written");
    let refused = BundleWriter::create(folder.path(), manifest()).await;
    assert_fails(refused, ErrorKind::Refused, "not empty");
    assert_eq!(fs::read_to_string(&precious).expect("the file is still there"), "keep");
}

#[tokio::test]
async fn a_bundle_is_continued_without_its_half_written_files() {
    let folder = folder();
    let directory = folder.path();
    let mut writer = BundleWriter::continuing(write_bundle(directory).await);
    let first = "history/message_event/2026-01-01.00001.ndjson";
    writer.add(new_file(first, FileKind::Rows, b"{\"a\":1}\n")).await.expect("the rows are written");
    writer.save_manifest().await.expect("the manifest is written");
    let half_written = directory.join("history/message_event/2026-01-02.00001.ndjson");
    fs::write(&half_written, "{\"a\":").expect("a file is left behind");

    let mut writer = BundleWriter::continuing(open(directory).await);
    assert_eq!(writer.remove_unlisted_below("history/").await.expect("the folder is cleaned"), 1);
    assert!(!half_written.exists());
    let second = "history/message_event/2026-01-02.00001.ndjson";
    writer.add(new_file(second, FileKind::Rows, b"{\"a\":2}\n")).await.expect("the rows are written");
    writer.save_manifest().await.expect("the manifest is written");
    let reader = open(directory).await;
    let paths: Vec<&str> = reader.manifest().files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths, [ROWS, first, second, BODIES]);
    assert_eq!(problems(directory).await, Vec::<String>::new());
}

#[test]
fn a_body_pack_keeps_empty_absent_and_large_bodies_apart() {
    let large = vec![7; 100_000];
    let bodies: [Option<&[u8]>; 4] = [Some(b""), Some(&[1, 2, 3]), None, Some(&large)];
    let mut pack = body_pack::BodyPack::default();
    assert!(pack.is_empty());
    for body in bodies {
        pack.add(body);
    }

    assert!(!pack.is_empty());
    let pack = pack.into_bytes();
    assert_eq!(body_pack::read(&pack), Ok(bodies.to_vec()));
    for (broken, problem) in [
        (&pack[..pack.len() - 5], "truncated body pack"),
        (&pack[..10], "truncated body pack"),
        (b"{\"formatVersion\"".as_slice(), "not a body pack"),
        (b"".as_slice(), "not a body pack"),
    ] {
        assert_eq!(body_pack::read(broken), Err(problem));
    }
}

#[tokio::test]
async fn secrets_open_only_with_the_passphrase_and_for_their_purpose() {
    let secret = b"-----BEGIN PRIVATE KEY----- super secret";
    let (stored, keys) = BundleKeys::create(PASSPHRASE).await.expect("the keys are created");
    let sealed = keys.seal(secret, "dkim").expect("the secret is sealed");
    assert!(!sealed.windows(5).any(|window| window == b"super"));
    assert_ne!(sealed, keys.seal(secret, "dkim").expect("the secret is sealed"));

    let opened = BundleKeys::open(&stored, PASSPHRASE).await.expect("the passphrase is right");
    assert_eq!(opened.digest_key(), keys.digest_key());
    assert_eq!(opened.open_secret(&sealed, "dkim").expect("the secret opens").as_slice(), secret);
    let mut changed = sealed.clone();
    changed[20] ^= 1;
    for (sealed, purpose) in [(&sealed, "webhook"), (&changed, "dkim"), (&Vec::new(), "dkim")] {
        let refused = opened.open_secret(sealed, purpose);
        assert_fails(refused, ErrorKind::DamagedBundle, "cannot be opened");
    }

    for (passphrase, kind, problem) in [
        ("another passphrase", ErrorKind::DamagedBundle, "wrong"),
        ("short", ErrorKind::Refused, "at least 12 characters"),
    ] {
        assert_fails(BundleKeys::open(&stored, passphrase).await, kind, problem);
    }

    assert_fails(BundleKeys::create("short").await, ErrorKind::Refused, "at least 12 characters");
}

#[tokio::test]
async fn broken_key_settings_are_refused_instead_of_used() {
    let (stored, _) = BundleKeys::create(PASSPHRASE).await.expect("the keys are created");
    for (secrets, problem) in [
        (BundleSecrets { scheme: "rot13".to_owned(), ..stored.clone() }, "does not know"),
        (BundleSecrets { iterations: u32::MAX, ..stored.clone() }, "does not know"),
        (BundleSecrets { iterations: 0, ..stored.clone() }, "damaged"),
        (BundleSecrets { salt: "%%%".to_owned(), ..stored.clone() }, "damaged"),
        (BundleSecrets { digest_key: String::new(), ..stored.clone() }, "damaged"),
    ] {
        assert_fails(BundleKeys::open(&secrets, PASSPHRASE).await, ErrorKind::DamagedBundle, problem);
    }
}

#[tokio::test]
async fn a_manifest_cannot_name_a_file_outside_the_bundle() {
    let folder = folder();
    let directory = folder.path().join("bundle");
    fs::create_dir(&directory).expect("the folder is created");
    fs::write(folder.path().join("outside.ndjson"), "{}").expect("a file is written");
    for path in [
        "../outside.ndjson",
        "a/../../outside.ndjson",
        "config/../../../outside.ndjson",
        "/etc/passwd",
        "//etc/passwd",
        "..",
        "../bundle-sibling/x",
        "./x",
        "",
    ] {
        let mut manifest = serde_json::to_value(manifest()).expect("the manifest is written");
        manifest["files"] = json!([
            { "path": path, "kind": "rows", "table": "tenant", "rows": 0, "bytes": 2, "sha256": "" },
        ]);
        write_manifest(&directory, &manifest);
        assert_fails(BundleReader::open(&directory).await, ErrorKind::DamagedBundle, "escapes");
    }
}

#[tokio::test]
async fn nothing_is_read_or_written_outside_the_bundle() {
    let folder = folder();
    let directory = folder.path().join("bundle");
    let reader = write_bundle(&directory).await;
    let outside = folder.path().join("outside.ndjson");
    fs::write(&outside, "{}").expect("a file is written");
    let mut writer = BundleWriter::continuing(reader.clone());
    for path in ["../outside.ndjson", "config/../../outside.ndjson", "/tmp/outside.ndjson"] {
        let mut file = reader.manifest().file(ROWS).expect("the rows are listed").clone();
        file.path = path.to_owned();
        assert_fails(reader.read(&file).await, ErrorKind::DamagedBundle, "escapes");
        assert_fails(reader.check(&file).await, ErrorKind::DamagedBundle, "escapes");
        let refused = writer.add(new_file(path, FileKind::Rows, b"evil")).await;
        assert_fails(refused, ErrorKind::Failed, "escapes");
    }

    assert_eq!(fs::read_to_string(outside).expect("the file is still there"), "{}");
}

#[tokio::test]
async fn a_trailing_separator_names_the_same_bundle() {
    let folder = folder();
    let directory = folder.path().join("bundle");
    let mut with_separator = directory.clone().into_os_string();
    with_separator.push("/");
    let reader = write_bundle(Path::new(&with_separator)).await;
    assert_eq!(reader.root(), open(&directory).await.root());
    assert_eq!(problems(&directory).await, Vec::<String>::new());
}

#[cfg(unix)]
#[tokio::test]
async fn only_the_owner_may_look_into_a_bundle() {
    use std::os::unix::fs::PermissionsExt as _;

    let folder = folder();
    let directory = folder.path().join("bundle");
    write_bundle(&directory).await;
    let mode = fs::metadata(&directory).expect("the folder exists").permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
}
