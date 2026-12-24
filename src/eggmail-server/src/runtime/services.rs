mod background;

use std::sync::Arc;
use std::time::Duration;

use eggmail_core::log::LogLevel;
use eggmail_core::{AbortSignal, BoxFuture};
use eggmail_imap_server::ImapServer;
use eggmail_smtp_server::SmtpServer;
use tokio::time::{Instant, MissedTickBehavior, interval, interval_at, timeout};

use self::background::Background;
use super::outbound::{Outbound, TlsReporting};
use super::{Acme, Runtime};
use crate::error::Result;
use crate::imap;
use crate::ingest::MailSubmission;

const TIME_TO_CLOSE_LISTENERS: Duration = Duration::from_secs(20);
const TIME_TO_LEAVE_THE_REPLICAS: Duration = Duration::from_secs(5);
const TIME_TO_SAVE_STATE: Duration = Duration::from_secs(10);
const BETWEEN_SAVES: Duration = Duration::from_secs(10);
const SAVES_PER_TLS_REPORT_SAVE: u32 = 6;
const BETWEEN_TLS_REPORTS: Duration = Duration::from_hours(1);
const COULD_NOT_JOIN: &str = "could not join the replica set at start; the periodic coordination will retry (the \
    destination ceilings are not shared until it succeeds)";
const COULD_NOT_LOAD_INBOUND: &str =
    "could not load the inbound domains at start; inbound mail is deferred with 451 until a refresh succeeds";

pub struct RunningServices {
    runtime: Arc<Runtime>,
    listeners: SmtpServer,
    imap: Option<ImapServer>,
    background: Background,
}

impl RunningServices {
    pub async fn start(runtime: Arc<Runtime>) -> Result<Self> {
        let mut background = Background::default();
        if let Some(inbound) = &runtime.intake.inbound {
            if let Err(error) = inbound.configuration.refresh().await {
                runtime.parts.log.write(LogLevel::Warning, "inbound", COULD_NOT_LOAD_INBOUND, Some(&error));
            }

            let configuration = Arc::clone(&inbound.configuration);
            background.start("inbound configuration", async move { configuration.run().await });
        }

        let listeners = runtime.intake.open_listeners(
            &runtime.parts,
            Arc::clone(&runtime.certificates) as _,
            runtime.mail_gate.clone(),
            MailSubmission {
                app_passwords: runtime.mail_access.app_passwords.clone(),
                sender: Arc::clone(&runtime.mailbox_sender),
            },
        )?;
        for (name, address) in listeners.addresses() {
            let message = format!("listener {name} on {address}");
            runtime.parts.log.write(LogLevel::Information, "smtp", &message, None);
        }

        let imap =
            imap::start(runtime.parts.settings(), Arc::clone(&runtime.certificates) as _, runtime.mail_access.clone())?;
        if let Some(imap) = &imap {
            let message = format!("mail apps on {}", imap.address());
            runtime.parts.log.write(LogLevel::Information, "imap", &message, None);
        }

        let mail_watch = Arc::clone(&runtime.mail_watch);
        background.start("mail watch", async move { mail_watch.run().await });
        if let Some(interval) = runtime.parts.settings().observability.queue_sample_interval {
            let sampler = Arc::clone(&runtime.queue_sampler);
            background.start("queue sampler", async move { match sampler.run(interval).await {} });
        }

        if runtime.parts.start_mode.delivers_mail() {
            start_mail_work(&runtime, &mut background).await;
        }

        Ok(Self { runtime, listeners, imap, background })
    }

    pub fn listeners(&self) -> &SmtpServer {
        &self.listeners
    }

    pub fn imap(&self) -> Option<&ImapServer> {
        self.imap.as_ref()
    }

    pub async fn unexpected_end(&mut self) -> String {
        self.background.unexpected_end().await
    }

    pub async fn stop(self) {
        let Self { runtime, listeners, imap, background } = self;
        runtime.backend_switch.stop().await;
        let close_imap = async {
            if let Some(imap) = imap {
                imap.stop(TIME_TO_CLOSE_LISTENERS).await;
            }
        };
        tokio::join!(listeners.stop(TIME_TO_CLOSE_LISTENERS), close_imap, background.stop());
        if !runtime.parts.start_mode.delivers_mail() {
            return;
        }

        if let Some(replicas) = &runtime.outbound.replicas {
            let _ = timeout(TIME_TO_LEAVE_THE_REPLICAS, replicas.leave()).await;
        }

        let _ = timeout(TIME_TO_SAVE_STATE, runtime.outbound.save_state()).await;
    }
}

async fn start_mail_work(runtime: &Arc<Runtime>, background: &mut Background) {
    if let Some(replicas) = &runtime.outbound.replicas {
        if let Err(error) = replicas.run_once().await {
            runtime.parts.log.write(LogLevel::Warning, "replicas", COULD_NOT_JOIN, Some(&error));
        }

        background.start("replica coordination", on_the_replicas(Arc::clone(&runtime.outbound)));
    }

    runtime.sending_limits.run_once().await;
    for (name, work) in WORK_FINISHED_BEFORE_STOPPING {
        let runtime = Arc::clone(runtime);
        background.start_until_stopped(name, move |stop| work(runtime, stop));
    }

    for (name, work) in ALWAYS_RUNNING {
        background.start(name, work(Arc::clone(runtime)));
    }

    if runtime.outbound.tls_reporting.is_some() {
        background.start("TLS reports", send_tls_reports(Arc::clone(runtime)));
    }

    if runtime.dmarc_reports.is_some() {
        let runtime = Arc::clone(runtime);
        background.start("DMARC reports", async move {
            if let Some(reports) = &runtime.dmarc_reports {
                reports.run().await;
            }
        });
    }

    if let Some(backups) = &runtime.backups {
        background.start("backups", Arc::clone(backups).run());
    }

    if let Some(upkeep) = &runtime.object_upkeep {
        let upkeep = Arc::clone(upkeep);
        background.start("object storage", async move { upkeep.run().await });
    }

    if let Some(Acme { renewal, listener }) = &runtime.acme {
        let renewal = Arc::clone(renewal);
        background.start("certificate renewal", async move { renewal.run().await });
        if let Some(listener) = listener {
            background.start("HTTP-01 listener", Arc::clone(listener).run());
        }
    }
}

type Work = fn(Arc<Runtime>) -> BoxFuture<'static, ()>;
type FinishingWork = fn(Arc<Runtime>, AbortSignal) -> BoxFuture<'static, ()>;

const WORK_FINISHED_BEFORE_STOPPING: [(&str, FinishingWork); 4] = [
    ("delivery", |runtime, stop| Box::pin(async move { runtime.outbound.delivery.run(stop.requested()).await })),
    ("inbound actions", |runtime, stop| Box::pin(async move { runtime.inbound_actions.run(stop.requested()).await })),
    ("mail import", |runtime, stop| Box::pin(async move { runtime.imports.run(stop).await })),
    ("mail from gateways", |runtime, stop| Box::pin(async move { runtime.gateway_connections.run(stop).await })),
];

const ALWAYS_RUNNING: [(&str, Work); 15] = [
    ("webhooks", |runtime| Box::pin(Arc::clone(&runtime.webhooks).run())),
    ("certificates", |runtime| Box::pin(async move { runtime.certificates.run().await })),
    ("maintenance", |runtime| Box::pin(async move { runtime.maintenance.run().await })),
    ("mailbox purge", |runtime| Box::pin(async move { runtime.mailbox_purge.run().await })),
    ("company upkeep", |runtime| Box::pin(async move { runtime.company_upkeep.run().await })),
    ("usage", |runtime| Box::pin(async move { runtime.usage_counter.run().await })),
    ("gateway", |runtime| Box::pin(async move { runtime.gateway.run().await })),
    ("sent mail", |runtime| Box::pin(async move { runtime.sent_mail.run().await })),
    ("mail clock", |runtime| Box::pin(async move { runtime.mail_clock.run().await })),
    ("browser notifications", |runtime| Box::pin(Arc::clone(&runtime.push).run())),
    ("bounce key rotation", |runtime| Box::pin(async move { runtime.bounce_keys.run().await })),
    ("sending limits", |runtime| Box::pin(async move { runtime.sending_limits.run().await })),
    ("domain verification", |runtime| Box::pin(async move { runtime.verification.run().await })),
    ("switch watcher", |runtime| Box::pin(async move { runtime.switch_watcher.run().await })),
    ("saved state", |runtime| Box::pin(async move { save_state_regularly(&runtime.outbound).await })),
];

async fn on_the_replicas(outbound: Arc<Outbound>) {
    if let Some(replicas) = &outbound.replicas {
        replicas.run().await;
    }
}

async fn save_state_regularly(outbound: &Outbound) {
    let mut ticks = interval_at(Instant::now() + BETWEEN_SAVES, BETWEEN_SAVES);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        for _ in 0..SAVES_PER_TLS_REPORT_SAVE {
            ticks.tick().await;
            outbound.save_sending_counters().await;
        }

        outbound.save_tls_report_counters().await;
    }
}

async fn send_tls_reports(runtime: Arc<Runtime>) {
    let Some(TlsReporting { sender, .. }) = &runtime.outbound.tls_reporting else {
        return;
    };
    let log = &runtime.parts.log;
    let mut ticks = interval(BETWEEN_TLS_REPORTS);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        match sender.run_once().await {
            Ok(0) => {}
            Ok(sent) => log.write(LogLevel::Information, "tlsrpt", &format!("sent {sent} TLS report(s)"), None),
            Err(error) => log.write(LogLevel::Error, "tlsrpt", "report run failed", Some(&error)),
        }
    }
}
