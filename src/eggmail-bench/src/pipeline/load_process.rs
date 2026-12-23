use std::path::Path;

use serde::Deserialize;
use tokio::process::Command;

use super::Traffic;
use crate::Result;
use crate::load::LatencyMilliseconds;
use crate::load::options::Login;

pub(super) struct LoadProcess<'a> {
    pub(super) generator: &'a Path,
    pub(super) port: u16,
    pub(super) traffic: Traffic,
    pub(super) starts_tls: bool,
    pub(super) login: Option<Login>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct MeasuredLoad {
    pub(super) accepted: u64,
    pub(super) messages_per_second: f64,
    pub(super) latency_ms: LatencyMilliseconds,
}

impl LoadProcess<'_> {
    pub(super) async fn run(&self) -> Result<MeasuredLoad> {
        let directory = tempfile::tempdir()?;
        let report = directory.path().join("load.json");
        let mut command = Command::new(self.generator);
        command.arg("load").args(self.arguments()).arg("--json").arg(&report).kill_on_drop(true);
        let ended = command.output().await?;
        if !ended.status.success() {
            let (output, errors) = (String::from_utf8_lossy(&ended.stdout), String::from_utf8_lossy(&ended.stderr));
            return Err(format!("the load generator failed ({}): {errors}\n{output}", ended.status).into());
        }

        Ok(serde_json::from_slice(&std::fs::read(report)?)?)
    }

    fn arguments(&self) -> Vec<String> {
        let Traffic { messages, connections, size, recipients } = self.traffic;
        let mut arguments = vec![
            format!("--port={}", self.port),
            format!("--messages={messages}"),
            format!("--connections={connections}"),
            format!("--size={size}"),
            format!("--rcpt={recipients}"),
        ];
        if self.starts_tls {
            arguments.push("--starttls".to_owned());
        }

        if let Some(Login { user, password }) = &self.login {
            arguments.push(format!("--auth={user}:{password}"));
        }

        arguments
    }
}
