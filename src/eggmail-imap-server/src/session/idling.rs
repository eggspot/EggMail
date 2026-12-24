use std::time::Duration;

use tokio::time::sleep;

use super::{Obeyed, Session};
use crate::connection::End;
use crate::response::Outcome;
use crate::service::{FolderWatch, ImapMailbox};

const MAX_LINE: usize = 100;

impl<M: ImapMailbox> Session<'_, M> {
    pub(super) async fn idle(&mut self) -> Obeyed {
        let mut watch = self.mailbox.watch().await?;
        self.connection.say("+ Waiting for changes");
        self.send_updates(true).await?;
        let (clock, options) = (&self.common.clock, &self.common.options);
        let started_at = clock.monotonic();
        let mut noticed_at = started_at;
        loop {
            self.connection.flush().await?;
            tokio::select! {
                line = self.connection.read_line(MAX_LINE, Duration::MAX) => {
                    let is_done = line?.trim_ascii_end().eq_ignore_ascii_case(b"DONE");
                    let done = Outcome::ok("Done waiting");
                    return Ok(if is_done { done } else { Outcome::bad("DONE was expected") });
                }
                is_open = watch.changed() => {
                    if !is_open {
                        return Err(End::Saying("The server is shutting down").into());
                    }

                    self.send_updates(true).await?;
                }
                () = sleep(options.access_check_interval) => {
                    self.check_access().await?;
                    if clock.elapsed_since(started_at) >= options.inactivity_timeout {
                        return Err(End::Saying("The connection was idle for too long").into());
                    }

                    if clock.elapsed_since(noticed_at) >= options.idle_notice_interval {
                        self.connection.say("* OK Still here");
                        noticed_at = clock.monotonic();
                    }
                }
            }
        }
    }
}
