use eggmail_storage::transfer::{StorageTransfer, TransferRow, TransferTable};

use crate::error::Result;

pub(super) struct Pages<'a> {
    transfer: &'a StorageTransfer,
    table: &'static TransferTable,
    day: Option<i64>,
    last: Option<TransferRow>,
}

impl<'a> Pages<'a> {
    pub(super) fn of(transfer: &'a StorageTransfer, table: &'static TransferTable, day: Option<i64>) -> Self {
        Self { transfer, table, day, last: None }
    }

    pub(super) async fn next(&mut self) -> Result<Vec<TransferRow>> {
        let rows = self.transfer.read_page(self.table, self.day, self.last.as_ref()).await?;
        self.last = rows.last().cloned().map(|mut last| {
            self.table.set_body(&mut last, Vec::new());
            last
        });
        Ok(rows)
    }
}
