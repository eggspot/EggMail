use std::collections::BTreeSet;
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

use bytes::Bytes;
use eggmail_storage::Part;
use eggmail_storage::records::SwitchStage;
use eggmail_storage::transfer::{ChunkOutcome, TransferChunk};
use eggmail_storage_portability::bundle::{BundleFile, BundleReader, FileKind, MANIFEST_NAME};
use eggmail_storage_portability::{ErrorKind, ImportScope, Progress, StartRequest, SwitchEngine, SwitchMode};
use serde_json::{Value, json};

use crate::rig::{Pair, START, assert_fails, importing, table, unobserved};
use crate::seed::{HISTORY_DAYS, TENANT, accept, fill, message};

async fn reader(pair: &Pair) -> BundleReader {
    BundleReader::open(&pair.bundle().directory).await.expect("the bundle is readable")
}

fn history_chunks(reader: &BundleReader) -> Vec<&BundleFile> {
    let files = reader.manifest().files.iter();
    files.filter(|file| file.kind == FileKind::Rows && file.path.starts_with("history/")).collect()
}

async fn applied_history(pair: &Pair, reader: &BundleReader) -> BTreeSet<String> {
    let switch_id = reader.manifest().switch_id;
    let applied = pair.target.storage.transfer.applied_chunks(switch_id, Part::History).await;
    applied.expect("the chunks are readable").into_iter().map(|chunk| chunk.chunk_id).collect()
}

async fn import_until(pair: &Pair, engine: &SwitchEngine, stops: impl Fn(&Progress) -> bool + Send + Sync) {
    let observer = |progress: &Progress| {
        if stops(progress) {
            engine.cancel();
        }
    };
    let cancelled = engine.import(&pair.bundle(), importing(ImportScope::All), &observer).await;
    assert_fails(cancelled, ErrorKind::Cancelled, "cancelled");
}

fn change_manifest(pair: &Pair, change: impl FnOnce(&mut Value)) {
    let path = pair.bundle().directory.join(MANIFEST_NAME);
    let json = fs::read(&path).expect("the manifest is readable");
    let mut manifest = serde_json::from_slice(&json).expect("the manifest is JSON");
    change(&mut manifest);
    fs::write(&path, manifest.to_string()).expect("the manifest is written");
}

fn is_inbound(entry: &Value, member: &str) -> bool {
    entry[member].as_str().is_some_and(|name| name.contains("inbound"))
}

between_stores! {
    async fn history_is_exported_day_by_day(pair) {
        fill(&pair.source).await;
        pair.exported().await;
        let reader = reader(&pair).await;
        let check = reader.check_all().await.expect("the bundle is checked");
        assert_eq!(check.problems, Vec::<String>::new());
        let mut days = BTreeSet::new();
        for file in history_chunks(&reader) {
            let day = file.day.as_deref().expect("a history chunk has a day");
            assert!(file.path.contains(&format!("/{day}.")), "{}", file.path);
            days.insert(day);
        }

        assert_eq!(days.len(), HISTORY_DAYS as usize);
        assert_eq!((days.first(), days.last()), (Some(&"2026-10-08"), Some(&"2026-10-12")));
        let events = reader.manifest().tables.iter().find(|table| table.name == "message_event");
        let events = events.expect("the events are listed").rows;
        assert_eq!(events, pair.source.count("message_event").await as u64);
        let has_bodies = |file: &BundleFile| {
            file.kind == FileKind::Bodies && file.path.starts_with("history/message_raw_retained/")
        };
        assert!(reader.manifest().files.iter().any(has_bodies));
    }

    async fn an_interrupted_export_continues_after_the_last_complete_day(pair) {
        fill(&pair.source).await;
        let engine = pair.engine();
        pair.quiesce(&engine).await;
        let observer = |progress: &Progress| {
            if progress.phase == "export-history" && progress.done == 2 {
                engine.cancel();
            }
        };
        let cancelled = engine.export(&pair.bundle(), false, &observer).await;
        assert_fails(cancelled, ErrorKind::Cancelled, "cancelled");
        let partial = reader(&pair).await;
        let history = partial.manifest().history;
        assert!(!history.is_complete && history.last_day.is_some());
        let days: BTreeSet<_> = history_chunks(&partial).into_iter().map(|file| file.day.clone()).collect();
        assert_eq!(days.len(), 2);
        let half_written = pair.bundle().directory.join("history/message_event/2999-01-01.00001.ndjson");
        fs::write(&half_written, "{\"half\":").expect("a file is left behind");

        let next = pair.engine();
        let exported = pair.export(&next).await;
        assert!(exported.is_history_complete && !half_written.exists());
        assert!(exported.notes.iter().any(|note| note.contains("Resumed")), "{:?}", exported.notes);
        pair.import(&next, ImportScope::All).await;
        pair.verified(&next).await;
        pair.assert_same_content(true).await;
    }

    async fn an_interrupted_history_import_continues_and_repeating_it_changes_nothing(pair) {
        fill(&pair.source).await;
        let engine = pair.exported().await;
        let reader = reader(&pair).await;
        let chunks = history_chunks(&reader).len() as u64;
        let reported = AtomicU64::new(0);
        import_until(&pair, &engine, |progress| {
            progress.phase == "import-history" && reported.fetch_add(1, Ordering::SeqCst) == 3
        })
        .await;
        assert_eq!(applied_history(&pair, &reader).await.len(), 4);
        let partial = pair.verified(&engine).await;
        assert_eq!((partial.history_chunks, partial.history_chunks_in_bundle), (4, chunks));
        assert!(partial.notes.iter().any(|note| note.contains("not complete")), "{:?}", partial.notes);

        let continued = pair.import(&pair.engine(), ImportScope::All).await;
        assert_eq!((continued.chunks, continued.history_chunks), (chunks - 4, chunks));
        assert_eq!(pair.target.stage().await, Some(SwitchStage::Importing), "new rows need a new verification");
        let repeated = pair.import(&pair.engine(), ImportScope::All).await;
        assert_eq!((repeated.chunks, repeated.rows), (0, 0));
        assert_eq!(pair.verified(&engine).await.history_chunks, chunks);
        pair.assert_same_content(true).await;
    }

    async fn a_chunk_whose_process_died_after_storing_it_is_not_applied_twice(pair) {
        fill(&pair.source).await;
        let engine = pair.exported().await;
        pair.import(&engine, ImportScope::WithoutHistory).await;
        let reader = reader(&pair).await;
        let index = table("message_index");
        let first = history_chunks(&reader).into_iter().find(|file| file.table == index.name()).expect("listed");
        let lines = String::from_utf8(reader.read(first).await.expect("the chunk is readable")).expect("UTF-8");
        let rows = lines.lines().map(|line| index.row_of_json(line).expect("the row is readable")).collect();
        let chunk = TransferChunk {
            switch_id: reader.manifest().switch_id,
            table: index,
            chunk_id: first.path.clone(),
            checksum: first.sha256.clone(),
            holds_rows: false,
        };
        let applied = pair.target.storage.transfer.apply_chunk(chunk, rows).await.expect("the chunk is applied");
        assert_eq!(applied, ChunkOutcome::Applied);
        let imported = pair.import(&engine, ImportScope::HistoryOnly).await;
        assert_eq!(imported.chunks_already_applied, 1);
        pair.verified(&engine).await;
        pair.assert_same_content(true).await;
    }

    async fn a_damaged_history_chunk_stops_the_import_until_it_is_repaired(pair) {
        fill(&pair.source).await;
        let engine = pair.exported().await;
        let reader = reader(&pair).await;
        let mut events = history_chunks(&reader).into_iter().filter(|file| file.table == "message_event");
        let victim = events.next_back().expect("the events are listed").path.clone();
        let path = pair.bundle().directory.join(&victim);
        let original = fs::read_to_string(&path).expect("the chunk is readable");
        fs::write(&path, original.replacen("message_id", "message_ld", 1)).expect("the chunk is changed");
        assert_fails(pair.try_import(&engine, ImportScope::All).await, ErrorKind::DamagedBundle, &victim);
        let applied = applied_history(&pair, &reader).await;
        assert!(!applied.is_empty() && !applied.contains(&victim), "{applied:?}");
        fs::write(&path, original).expect("the chunk is repaired");
        pair.import(&engine, ImportScope::All).await;
        pair.verified(&engine).await;
        pair.assert_same_content(true).await;
    }

    async fn history_can_follow_after_the_activation(pair) {
        fill(&pair.source).await;
        let engine = pair.engine();
        let request = StartRequest { copies_history_after_activation: true, ..pair.request(SwitchMode::Quiesce) };
        engine.start(&request, &unobserved).await.expect("the switch starts");
        pair.export(&engine).await;
        let imported = pair.import(&engine, ImportScope::WithoutHistory).await;
        assert!(imported.notes.iter().any(|note| note.contains("left out")), "{:?}", imported.notes);
        assert_eq!(pair.target.count("message_index").await, 0);
        let report = pair.verified(&engine).await;
        assert!(report.notes.iter().any(|note| note.contains("not complete")), "{:?}", report.notes);
        engine.confirm().await.expect("the target is confirmed");
        engine.activate().await.expect("the target is activated");
        pair.target.activate().await;

        let fresh = message(START, &["fresh@example.org"], Bytes::from_static(b"Subject: fresh\r\n\r\n"));
        let fresh_id = fresh.message_id;
        accept(&pair.target, fresh).await;
        let early = engine.finalize(false, None).await;
        assert_fails(early, ErrorKind::Refused, "History is not fully copied");
        let backfilled = pair.import(&engine, ImportScope::HistoryOnly).await;
        assert_eq!(backfilled.history_chunks, backfilled.history_chunks_in_bundle);
        assert_eq!(pair.target.stage().await, Some(SwitchStage::Active));
        let report = pair.verified(&engine).await;
        assert_eq!(report.history_chunks, report.history_chunks_in_bundle);

        let events = pair.target.storage.history.events(TENANT, fresh_id).await.expect("the history is readable");
        assert!(!events.is_empty());
        let (old, new) = (pair.source.content_of("message_index").await, pair.target.content_of("message_index").await);
        assert!(old.is_subset(&new));
        assert_eq!(new.len(), old.len() + 1);
        engine.finalize(false, None).await.expect("the switch is finalized");
    }

    async fn skipped_history_stays_in_the_source(pair) {
        fill(&pair.source).await;
        let engine = pair.engine();
        let request = StartRequest { skips_history: true, ..pair.request(SwitchMode::Quiesce) };
        engine.start(&request, &unobserved).await.expect("the switch starts");
        let exported = engine.export(&pair.bundle(), true, &unobserved).await.expect("the bundle is exported");
        assert!(exported.notes.iter().any(|note| note.contains("not exported")), "{:?}", exported.notes);
        let reader = reader(&pair).await;
        assert!(!reader.manifest().history.is_included && history_chunks(&reader).is_empty());
        let imported = pair.import(&engine, ImportScope::All).await;
        assert!(imported.notes.iter().any(|note| note.contains("no history")), "{:?}", imported.notes);
        pair.verified(&engine).await;
        assert_eq!(pair.target.count("message_index").await, 0);
        assert!(pair.source.count("message_index").await > 0);
    }

    async fn a_cancelled_import_is_continued_by_the_next_one(pair) {
        fill(&pair.source).await;
        let engine = pair.exported().await;
        import_until(&pair, &engine, |progress| progress.table == Some("domain")).await;
        assert_eq!(pair.target.stage().await, Some(SwitchStage::Importing));
        assert!(pair.target.count("tenant").await > 0);
        assert_eq!(pair.target.count("delivery_queue").await, 0);
        pair.import(&pair.engine(), ImportScope::All).await;
        pair.verified(&engine).await;
        pair.assert_same_content(true).await;
    }

    async fn only_one_operation_runs_at_a_time(pair) {
        fill(&pair.source).await;
        let engine = pair.engine();
        pair.quiesce(&engine).await;
        let second = std::sync::Mutex::new(None);
        let observer = |_: &Progress| {
            let refused = answer_at_once(engine.confirm());
            second.lock().expect("no test panicked").get_or_insert(refused);
        };
        engine.export(&pair.bundle(), false, &observer).await.expect("the bundle is exported");
        let refused = second.into_inner().expect("no test panicked").flatten().expect("it was tried and answered");
        assert_fails(refused, ErrorKind::Refused, "still running");
    }

    async fn tables_the_bundle_does_not_have_stay_empty(pair) {
        fill(&pair.source).await;
        let engine = pair.exported().await;
        let reader = reader(&pair).await;
        for file in reader.manifest().files.iter().filter(|file| file.path.contains("inbound")) {
            fs::remove_file(reader.root().join(&file.path)).expect("the file is removed");
        }

        change_manifest(&pair, |manifest| {
            for (list, member) in [("files", "path"), ("tables", "name")] {
                let entries = manifest[list].as_array_mut().expect("the manifest lists them");
                entries.retain(|entry| !is_inbound(entry, member));
            }
        });
        pair.import(&engine, ImportScope::All).await;
        pair.verified(&engine).await;
        for name in ["inbound_message", "inbound_message_raw", "inbound_route", "inbound_domain_settings"] {
            assert_eq!(pair.target.count(name).await, 0, "{name}");
        }

        assert_eq!(pair.source.content_of("domain").await, pair.target.content_of("domain").await);
    }

    async fn a_manifest_that_counts_held_mail_wrongly_is_found(pair) {
        fill(&pair.source).await;
        let engine = pair.exported().await;
        pair.import(&engine, ImportScope::All).await;
        pair.verified(&engine).await;
        change_manifest(&pair, |manifest| {
            let tables = manifest["tables"].as_array_mut().expect("the manifest lists the tables");
            let inbound = tables.iter_mut().find(|table| table["name"] == "inbound_message").expect("it is listed");
            assert_eq!((&inbound["rows"], &inbound["heldRows"]), (&json!(3), &json!(1)));
            inbound["heldRows"] = json!(3);
        });
        let report = pair.verify(&engine).await;
        assert_eq!(report.problems.len(), 1, "{:?}", report.problems);
        assert!(report.problems[0].starts_with("queue: "), "{:?}", report.problems);
        change_manifest(&pair, |manifest| {
            manifest["tables"][0].as_object_mut().expect("a table is an object").remove("heldRows");
        });
        let refused = engine.verify(&pair.bundle(), &unobserved).await;
        assert_fails(refused, ErrorKind::DamagedBundle, "heldRows");
    }
}

fn answer_at_once<T>(work: impl Future<Output = T>) -> Option<T> {
    let mut work = std::pin::pin!(work);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match work.as_mut().poll(&mut context) {
        std::task::Poll::Ready(result) => Some(result),
        std::task::Poll::Pending => None,
    }
}
