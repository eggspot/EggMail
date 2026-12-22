use rusqlite::Connection;
use time::macros::datetime;
use uuid::Uuid;

use super::SqliteSession;
use crate::engine::{Row, Value, values};
use crate::error::StorageErrorKind;

const INSERT: &str = "INSERT INTO sample (number, id, words, bytes, at, flag) VALUES ($1, $2, $3, $4, $5, $6)";
const SELECT: &str = "SELECT id, words, bytes, at, flag FROM sample WHERE number = $1";

fn session() -> SqliteSession {
    let mut session = SqliteSession::new(Connection::open_in_memory().expect("a database in memory opens"));
    let table = "CREATE TABLE sample (number INTEGER PRIMARY KEY, id BLOB, words TEXT, bytes BLOB, at INTEGER, \
        flag INTEGER) STRICT";
    session.run_script(table).expect("the table is created");
    session
}

fn insert_empty(session: &mut SqliteSession, number: i64) -> crate::error::Result<u64> {
    let nothing = [Value::Int(number), Value::Null, Value::Null, Value::Null, Value::Null, Value::Null];
    session.execute(INSERT, &nothing)
}

fn row(session: &mut SqliteSession, number: i64) -> Row {
    session.query(SELECT, &values![number]).expect("the row is readable").pop().expect("the row exists")
}

fn count(session: &mut SqliteSession) -> i64 {
    session.number("SELECT count(*) FROM sample").expect("the rows are counted")
}

#[test]
fn every_kind_of_value_is_read_back() {
    let mut session = session();
    let id = Uuid::now_v7();
    let at = datetime!(2026-10-12 12:30:15.123 UTC);
    let long_text = format!("{}é", "x".repeat(5000));
    let parameters = values![1_i64, id, long_text.as_str(), vec![0_u8, 1, 255], at, true];
    assert_eq!(session.execute(INSERT, &parameters).expect("the row is stored"), 1);
    let mut row = row(&mut session, 1);
    assert_eq!(row.id().expect("an id"), id);
    assert_eq!(row.text().expect("a text"), long_text);
    assert_eq!(row.bytes().expect("bytes"), [0, 1, 255]);
    assert_eq!(row.time().expect("a time"), at);
    assert!(row.flag().expect("a flag"));
}

#[test]
fn an_empty_text_and_empty_bytes_are_not_null() {
    let mut session = session();
    let parameters = values![1_i64, None::<Uuid>, "", Vec::<u8>::new(), None::<i64>, None::<i64>];
    session.execute(INSERT, &parameters).expect("the row is stored");
    let mut row = row(&mut session, 1);
    assert_eq!(row.opt_id().expect("no id"), None);
    assert_eq!(row.opt_text().expect("a text").as_deref(), Some(""));
    assert_eq!(row.opt_bytes().expect("bytes"), Some(Vec::new()));
}

#[test]
fn a_null_or_a_value_of_another_type_is_damage_where_a_value_is_required() {
    let mut session = session();
    insert_empty(&mut session, 1).expect("the row is stored");
    let mut found = row(&mut session, 1);
    assert_eq!(found.id().expect_err("the id is missing").kind(), StorageErrorKind::Damaged);
    assert_eq!(found.text().expect_err("the text is missing").kind(), StorageErrorKind::Damaged);
    assert_eq!(found.bytes().expect_err("the bytes are missing").kind(), StorageErrorKind::Damaged);
    let mut found = row(&mut session, 1);
    assert_eq!(found.opt_id().expect("no id"), None);
    assert_eq!(found.opt_text().expect("no text"), None);

    let mut rows = session.query("SELECT 'words'", &[]).expect("the text is readable");
    assert_eq!(rows[0].int().expect_err("a text is no number").kind(), StorageErrorKind::Damaged);
    assert_eq!(rows[0].int().expect_err("there is one column").kind(), StorageErrorKind::Damaged);
}

#[test]
fn parameters_are_bound_by_their_number() {
    let mut session = session();
    let reversed = "INSERT INTO sample (words, number) VALUES ($2, $1)";
    session.execute(reversed, &values![7_i64, "seven"]).expect("the row is stored");
    let mut found = row(&mut session, 7);
    found.opt_id().expect("no id");
    assert_eq!(found.text().expect("a text"), "seven");
    let twice = session.number("SELECT count(*) FROM sample WHERE number = 7 OR number = 7").expect("a number");
    assert_eq!(twice, 1);
    let missing = session.execute(reversed, &values![8_i64]).expect_err("the second value is missing");
    assert_eq!(missing.kind(), StorageErrorKind::Failed);
    assert_eq!(count(&mut session), 1);
}

#[test]
fn a_statement_stays_usable_after_a_conflict() {
    let mut session = session();
    insert_empty(&mut session, 1).expect("the row is stored");
    assert!(insert_empty(&mut session, 1).expect_err("the number is taken").is_conflict());
    assert_eq!(insert_empty(&mut session, 2).expect("the next row is stored"), 1);
}

#[test]
fn a_rollback_undoes_everything_since_the_beginning() {
    let mut session = session();
    session.begin().expect("a transaction starts");
    insert_empty(&mut session, 1).expect("the row is stored");
    assert_eq!(count(&mut session), 1);
    session.roll_back();
    assert_eq!(count(&mut session), 0);
    session.roll_back();

    session.begin().expect("a transaction starts");
    insert_empty(&mut session, 2).expect("the row is stored");
    session.commit().expect("the transaction is saved");
    assert_eq!(count(&mut session), 1);
}

#[test]
fn a_new_transaction_replaces_an_abandoned_one() {
    let mut session = session();
    session.begin().expect("a transaction starts");
    insert_empty(&mut session, 1).expect("the row is stored");
    session.begin().expect("another transaction starts");
    session.commit().expect("the transaction is saved");
    assert_eq!(count(&mut session), 0);
}
