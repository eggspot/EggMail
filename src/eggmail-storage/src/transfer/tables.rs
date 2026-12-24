use std::collections::BTreeMap;
use std::sync::LazyLock;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::{SecretPurpose, hex};
use serde::ser::{Serialize, SerializeMap as _, Serializer};
use uuid::Uuid;

use crate::engine::{Part, Row, Value};
use crate::error::{Result, StorageError};
use crate::instants;
use crate::records::InboundActionState;
use crate::schema::tables::{Column, ColumnKind, TABLES, Table};

const HOLD: &str = "transfer_switch_id";

const TRANSFERRED: [(&str, Rules); 90] = [
    ("tenant", Rules::PLAIN),
    ("api_key", Rules::PLAIN),
    ("admin_api_key", Rules::PLAIN),
    ("smtp_credential", Rules::PLAIN),
    ("dashboard_user", Rules::PLAIN),
    ("user_external_login", Rules::PLAIN),
    ("dashboard_session", Rules::PLAIN),
    ("domain", Rules::PLAIN),
    ("dkim_key", Rules::with_secret("private_key_protected", SecretPurpose::DkimKey)),
    ("verp_key", Rules::with_secret("key_protected", SecretPurpose::VerpKey)),
    ("object_encryption_key", Rules::with_secret("key_protected", SecretPurpose::ObjectEncryptionKey)),
    ("suppression", Rules::PLAIN),
    ("webhook_endpoint", Rules::with_secret("secret_protected", SecretPurpose::WebhookSecret)),
    ("setting", Rules::REPLACING),
    ("tls_policy", Rules::PLAIN),
    ("relay_route", Rules::with_secret("password_protected", SecretPurpose::RelayPassword)),
    ("certificate", Rules::with_secret("private_key_protected", SecretPurpose::TlsPrivateKey)),
    ("acme_account", Rules::with_secret("account_key_protected", SecretPurpose::AcmeAccountKey)),
    ("acme_renewal", Rules { emptied: Some("challenge_state_json"), ..Rules::PLAIN }),
    ("domain_record_check", Rules::PLAIN),
    ("tls_rpt_bucket", Rules::PLAIN),
    ("sending_counter", Rules::REPLACING),
    ("inbound_domain_settings", Rules::PLAIN),
    ("inbound_route", Rules::PLAIN),
    ("mailbox", Rules::PLAIN),
    ("mailbox_address", Rules::PLAIN),
    ("mailbox_member", Rules::PLAIN),
    ("mailbox_signature", Rules::PLAIN),
    ("app_password", Rules::PLAIN),
    ("agent_connection", Rules::PLAIN),
    ("user_access_token", Rules::PLAIN),
    ("oauth_client", Rules::PLAIN),
    (
        "mail_import",
        Rules { is_leased: true, ..Rules::with_secret("connection_protected", SecretPurpose::ImportConnection) },
    ),
    ("gateway_link", Rules::PLAIN),
    ("gateway_address", Rules::PLAIN),
    ("gateway_connection", Rules::with_secret("secret_protected", SecretPurpose::GatewaySecret)),
    ("second_factor", Rules::with_secret("secret_protected", SecretPurpose::SecondFactor)),
    ("recovery_code", Rules::PLAIN),
    ("identity_provider", Rules::with_secret("client_secret_protected", SecretPurpose::IdentityProvider)),
    ("audit_entry", Rules::PLAIN),
    ("sender_rule", Rules::PLAIN),
    ("company_rule", Rules::PLAIN),
    ("mail_group", Rules::PLAIN),
    ("mail_group_member", Rules::PLAIN),
    ("legal_hold", Rules::PLAIN),
    ("dmarc_report", Rules::PLAIN),
    ("dmarc_report_row", Rules::PLAIN),
    ("dmarc_observation", Rules::PLAIN),
    ("push_subscription", Rules::PLAIN),
    ("user_preference", Rules::PLAIN),
    ("sending_address", Rules::PLAIN),
    ("collection", Rules::PLAIN),
    ("collection_item", Rules::PLAIN),
    ("collection_share", Rules::PLAIN),
    ("usage_snapshot", Rules::PLAIN),
    ("history_usage", Rules::PLAIN),
    ("stat_aggregate", Rules::PLAIN),
    ("stat_meta", Rules::REPLACING),
    ("recent_event", Rules { generated: Some("seq"), ..Rules::PLAIN }),
    ("webhook_attempt", Rules { generated: Some("seq"), ..Rules::PLAIN }),
    ("delivery_queue", Rules { is_leased: true, hold: Hold::Every, ..Rules::PLAIN }),
    ("message_spool", Rules::with_body("raw")),
    ("sent_mail_outcome", Rules::PLAIN),
    ("webhook_outbox", Rules { is_leased: true, hold: Hold::Every, ..Rules::PLAIN }),
    ("api_idempotency_key", Rules::PLAIN),
    ("inbound_message", Rules { is_leased: true, hold: Hold::PendingActions, ..Rules::PLAIN }),
    ("inbound_message_raw", Rules::with_body("raw")),
    ("message_index", Rules::PLAIN),
    ("message_recipient", Rules::PLAIN),
    ("message_event", Rules::PLAIN),
    ("message_content", Rules::PLAIN),
    ("message_raw_retained", Rules::with_body("raw")),
    ("mail_state", Rules::PLAIN),
    ("mail_folder", Rules::PLAIN),
    ("mail_folder_thread", Rules::PLAIN),
    ("mail_body", Rules::with_body("raw")),
    ("mail_message", Rules::PLAIN),
    ("mail_search", Rules::PLAIN),
    ("mail_removal", Rules::PLAIN),
    ("mail_contact", Rules::PLAIN),
    ("mail_upload", Rules::with_body("content")),
    ("mail_approval", Rules::PLAIN),
    ("agent_activity", Rules::PLAIN),
    ("mail_rule", Rules::PLAIN),
    ("mailbox_preference", Rules::PLAIN),
    ("auto_reply_sent", Rules::PLAIN),
    ("mail_label", Rules::PLAIN),
    ("mail_template", Rules::PLAIN),
    ("mail_timer", Rules::PLAIN),
    ("held_message", Rules::PLAIN),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hold {
    None,
    Every,
    PendingActions,
}

#[derive(Debug, Clone, Copy)]
struct Rules {
    secret: Option<(&'static str, SecretPurpose)>,
    body: Option<&'static str>,
    emptied: Option<&'static str>,
    generated: Option<&'static str>,
    hold: Hold,
    is_leased: bool,
    replaces_existing: bool,
}

impl Rules {
    const PLAIN: Self = Self {
        secret: None,
        body: None,
        emptied: None,
        generated: None,
        hold: Hold::None,
        is_leased: false,
        replaces_existing: false,
    };
    const REPLACING: Self = Self { replaces_existing: true, ..Self::PLAIN };

    const fn with_secret(column: &'static str, purpose: SecretPurpose) -> Self {
        Self { secret: Some((column, purpose)), ..Self::PLAIN }
    }

    const fn with_body(column: &'static str) -> Self {
        Self { body: Some(column), ..Self::PLAIN }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TransferRow {
    pub(super) cells: Vec<Value<'static>>,
}

#[derive(Debug)]
pub struct TransferTable {
    table: &'static Table,
    rules: Rules,
}

static ALL: LazyLock<Vec<TransferTable>> = LazyLock::new(|| {
    let table_named = |name: &str| TABLES.iter().find(|table| table.name == name);
    TRANSFERRED
        .iter()
        .filter_map(|(name, rules)| Some(TransferTable { table: table_named(name)?, rules: *rules }))
        .collect()
});

impl TransferTable {
    pub fn all() -> &'static [Self] {
        &ALL
    }

    pub fn of_part(part: Part) -> impl DoubleEndedIterator<Item = &'static Self> {
        ALL.iter().filter(move |table| table.part() == part)
    }

    pub fn named(name: &str) -> Option<&'static Self> {
        ALL.iter().find(|table| table.name() == name)
    }

    pub fn name(&self) -> &'static str {
        self.table.name
    }

    pub fn part(&self) -> Part {
        self.table.part
    }

    pub fn is_split_by_day(&self) -> bool {
        self.part() == Part::History
    }

    pub fn has_hold(&self) -> bool {
        self.rules.hold != Hold::None
    }

    pub fn is_held(&self, row: &TransferRow) -> bool {
        match self.rules.hold {
            Hold::None => false,
            Hold::Every => true,
            Hold::PendingActions => self.cell(row, "action_state") == Some(&Value::from(InboundActionState::Pending)),
        }
    }

    pub fn secret_purpose(&self) -> Option<SecretPurpose> {
        self.rules.secret.map(|(_, purpose)| purpose)
    }

    pub fn secret<'a>(&self, row: &'a TransferRow) -> Option<&'a [u8]> {
        let (column, _) = self.rules.secret?;
        bytes_of(self.cell(row, column)?)
    }

    pub fn set_secret(&self, row: &mut TransferRow, secret: Vec<u8>) {
        if let Some((column, _)) = self.rules.secret {
            self.set(row, column, Value::from(secret));
        }
    }

    pub fn has_body(&self) -> bool {
        self.rules.body.is_some()
    }

    pub fn body<'a>(&self, row: &'a TransferRow) -> Option<&'a [u8]> {
        bytes_of(self.cell(row, self.rules.body?)?)
    }

    pub fn set_body(&self, row: &mut TransferRow, body: Vec<u8>) {
        if let Some(column) = self.rules.body {
            self.set(row, column, Value::from(body));
        }
    }

    pub fn to_json(&self, row: &TransferRow) -> Result<String> {
        self.write_json(row, true)
    }

    pub fn canonical(&self, row: &TransferRow) -> Result<String> {
        let mut canonical = self.write_json(row, false)?;
        if let Some(body) = self.body(row) {
            canonical.push('|');
            canonical.push_str(&hex::encode(aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, body).as_ref()));
        }

        Ok(canonical)
    }

    pub fn row_of_json(&self, json: &str) -> Result<TransferRow> {
        let mut fields: BTreeMap<String, serde_json::Value> = serde_json::from_str(json).map_err(|error| {
            StorageError::invalid_input(format!("A row of {} is not a JSON object.", self.name())).caused_by(error)
        })?;
        let mut cells = Vec::with_capacity(self.columns().len());
        for column in self.columns() {
            let cell = match fields.remove(column.name).filter(|_| self.is_written(column)) {
                Some(field) => cell_of_json(column.kind, &field).ok_or_else(|| {
                    StorageError::invalid_input(format!("{}.{} has a value of another type.", self.name(), column.name))
                })?,
                None => Value::Null,
            };
            cells.push(cell);
        }

        match fields.into_keys().next() {
            Some(unknown) => Err(StorageError::invalid_input(format!("{} has no column {unknown}.", self.name()))),
            None => Ok(TransferRow { cells }),
        }
    }

    pub(super) fn columns(&self) -> &'static [Column] {
        self.table.columns
    }

    pub(super) fn key(&self) -> &'static [&'static str] {
        self.table.key
    }

    pub(super) fn body_column(&self) -> Option<&'static str> {
        self.rules.body
    }

    pub(super) fn key_of(&self, row: &TransferRow) -> Vec<Value<'static>> {
        self.key().iter().filter_map(|column| self.cell(row, column).cloned()).collect()
    }

    pub(super) fn read(&self, row: &mut Row) -> Result<TransferRow> {
        let cells = self.columns().iter().map(|column| read_cell(row, column.kind)).collect::<Result<_>>()?;
        let mut row = TransferRow { cells };
        self.clear_lease(&mut row);
        if let Some(column) = self.rules.emptied {
            self.set(&mut row, column, Value::Null);
        }

        if self.has_hold() {
            self.set(&mut row, HOLD, Value::Null);
        }

        Ok(row)
    }

    pub(super) fn prepare_for_import(&self, row: &mut TransferRow, hold: Option<Uuid>) {
        self.clear_lease(row);
        if self.is_held(row) {
            self.set(row, HOLD, hold.into());
        }
    }

    pub(super) fn insert_sql(&self) -> String {
        let columns: Vec<&str> = self.inserted().map(|(_, column)| column.name).collect();
        let placeholders: Vec<String> = (1..=columns.len()).map(|number| format!("${number}")).collect();
        let mut sql =
            format!("INSERT INTO {} ({}) VALUES ({})", self.name(), columns.join(", "), placeholders.join(", "));
        if self.rules.replaces_existing {
            let changed: Vec<String> = columns
                .iter()
                .filter(|column| !self.key().contains(column))
                .map(|column| format!("{column} = excluded.{column}"))
                .collect();
            let key = self.key().join(", ");
            sql.push_str(&format!(" ON CONFLICT ({key}) DO UPDATE SET {}", changed.join(", ")));
        }

        sql
    }

    pub(super) fn insert_values(&self, row: &TransferRow) -> Vec<Value<'static>> {
        self.inserted().filter_map(|(position, _)| row.cells.get(position).cloned()).collect()
    }

    pub(super) fn hold_sql(&self) -> Option<String> {
        let pending = match self.rules.hold {
            Hold::None => return None,
            Hold::Every => String::new(),
            Hold::PendingActions => format!(" AND action_state = {}", InboundActionState::Pending.number()),
        };
        Some(format!("UPDATE {} SET {HOLD} = $1 WHERE {HOLD} IS NULL{pending}", self.name()))
    }

    pub(super) fn release_sql(&self) -> Option<String> {
        self.has_hold().then(|| format!("UPDATE {} SET {HOLD} = NULL WHERE {HOLD} = $1", self.name()))
    }

    pub(super) fn count_held_sql(&self) -> Option<String> {
        self.has_hold().then(|| format!("SELECT COUNT(*) FROM {} WHERE {HOLD} = $1", self.name()))
    }

    fn inserted(&self) -> impl Iterator<Item = (usize, &'static Column)> {
        let generated = self.rules.generated;
        self.columns().iter().enumerate().filter(move |(_, column)| Some(column.name) != generated)
    }

    fn is_written(&self, column: &Column) -> bool {
        let name = Some(column.name);
        name != self.rules.body
            && name != self.rules.emptied
            && name != self.rules.generated
            && !(self.has_hold() && column.name == HOLD)
    }

    fn write_json(&self, row: &TransferRow, with_secret: bool) -> Result<String> {
        serde_json::to_string(&WrittenRow { table: self, row, with_secret }).map_err(|error| {
            StorageError::failed(format!("A row of {} cannot be written.", self.name())).caused_by(error)
        })
    }

    fn clear_lease(&self, row: &mut TransferRow) {
        if self.rules.is_leased {
            self.set(row, "lease_owner", Value::Null);
            self.set(row, "lease_until", Value::from(instants::EPOCH));
        }
    }

    fn position(&self, column: &str) -> Option<usize> {
        self.columns().iter().position(|known| known.name == column)
    }

    fn cell<'a>(&self, row: &'a TransferRow, column: &str) -> Option<&'a Value<'static>> {
        row.cells.get(self.position(column)?)
    }

    fn set(&self, row: &mut TransferRow, column: &str, value: Value<'static>) {
        if let Some(cell) = self.position(column).and_then(|position| row.cells.get_mut(position)) {
            *cell = value;
        }
    }
}

struct WrittenRow<'a> {
    table: &'a TransferTable,
    row: &'a TransferRow,
    with_secret: bool,
}

impl Serialize for WrittenRow<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let secret = self.table.rules.secret.map(|(column, _)| column).filter(|_| !self.with_secret);
        let mut map = serializer.serialize_map(None)?;
        for (column, cell) in self.table.columns().iter().zip(&self.row.cells) {
            if !self.table.is_written(column) || secret == Some(column.name) {
                continue;
            }

            match cell {
                Value::Null | Value::List(_) => {}
                Value::Flag(flag) => map.serialize_entry(column.name, flag)?,
                Value::Int(number) => map.serialize_entry(column.name, number)?,
                Value::Text(text) => map.serialize_entry(column.name, text)?,
                Value::Bytes(bytes) => map.serialize_entry(column.name, &STANDARD.encode(bytes))?,
                Value::Id(id) => map.serialize_entry(column.name, id)?,
                Value::Time(time) => map.serialize_entry(column.name, &instants::to_milliseconds(*time))?,
            }
        }

        map.end()
    }
}

fn bytes_of<'a>(cell: &'a Value<'static>) -> Option<&'a [u8]> {
    match cell {
        Value::Bytes(bytes) => Some(bytes),
        _ => None,
    }
}

fn read_cell(row: &mut Row, kind: ColumnKind) -> Result<Value<'static>> {
    Ok(match kind {
        ColumnKind::Id => row.opt_id()?.into(),
        ColumnKind::Text => row.opt_text()?.into(),
        ColumnKind::Int => row.opt_int()?.into(),
        ColumnKind::Flag => row.opt_flag()?.into(),
        ColumnKind::Time => row.opt_time()?.into(),
        ColumnKind::Bytes => row.opt_bytes()?.into(),
    })
}

fn cell_of_json(kind: ColumnKind, field: &serde_json::Value) -> Option<Value<'static>> {
    if field.is_null() {
        return Some(Value::Null);
    }

    Some(match kind {
        ColumnKind::Id => Value::from(Uuid::try_parse(field.as_str()?).ok()?),
        ColumnKind::Text => Value::from(field.as_str()?.to_owned()),
        ColumnKind::Int => Value::from(field.as_i64()?),
        ColumnKind::Flag => Value::from(field.as_bool()?),
        ColumnKind::Time => Value::from(instants::from_milliseconds(field.as_i64()?)),
        ColumnKind::Bytes => Value::from(STANDARD.decode(field.as_str()?).ok()?),
    })
}
