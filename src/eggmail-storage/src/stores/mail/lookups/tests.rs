use rusqlite::Connection;
use uuid::Uuid;

use super::{SAME_CONTENT, SAME_ID_IN_FOLDER, SENT_COPY, ids_in_threads, messages_by_id, threads_by_header_id};
use crate::engine::Part;
use crate::schema;
use crate::stores::mail::message_rows::MessageRow;
use crate::stores::stored;

const MANY: usize = 100;

fn plan_of(sql: &str) -> Vec<String> {
    let connection = Connection::open_in_memory().expect("SQLite opens");
    for (_, step) in schema::sqlite_steps(Part::Mail) {
        connection.execute_batch(step).expect("the schema is valid");
    }

    let mut statement = connection.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).expect("the statement is valid");
    let mut rows = statement.raw_query();
    let mut steps = Vec::new();
    while let Some(row) = rows.next().expect("the plan is readable") {
        steps.push(row.get(3).expect("a step has a text"));
    }

    steps
}

#[track_caller]
fn finds_messages_by(columns: &[&str], sql: &str) {
    let plan = plan_of(sql);
    let searches: Vec<_> = plan.iter().filter(|step| step.contains("mail_message")).collect();
    assert_eq!(searches.len(), columns.len(), "{plan:#?}");
    for column in columns {
        let wanted = format!("{column}=?");
        assert!(searches.iter().any(|step| step.contains(&wanted)), "nothing is found by {column}: {plan:#?}");
    }
}

#[test]
fn a_message_is_never_looked_up_by_reading_its_whole_mailbox() {
    let whole = |rest: &str| stored::select_sql::<MessageRow>(rest);
    finds_messages_by(&["AND id", "message_id_header"], &whole(SAME_ID_IN_FOLDER));
    finds_messages_by(&["AND id", "body_id"], &whole(SAME_CONTENT));
    finds_messages_by(&["AND id", "outbound_message_id"], &whole(SENT_COPY));
}

#[test]
fn neither_are_several_messages() {
    let (ids, headers) = (vec![Uuid::nil(); MANY], vec![String::new(); MANY]);
    let headers: Vec<_> = headers.iter().collect();
    for count in [1, 2, MANY] {
        finds_messages_by(&["AND id"], messages_by_id(Uuid::nil(), &ids[..count]).sql());
        finds_messages_by(&["message_id_header"], threads_by_header_id(Uuid::nil(), &headers[..count]).sql());
        let of_threads = ids_in_threads(Uuid::nil(), Uuid::nil(), &ids[..count]);
        finds_messages_by(&["AND id", "thread_id"], of_threads.sql());
    }
}
