use std::sync::Arc;

use eggmail_mcp::server::serve_on_standard_streams;

use super::{Exit, Outcome, Refusal, agent_server};
use crate::settings::layers::SettingInputs;

const USAGE: &str = "Usage: mta mcp [--server URL] [--key-file FILE]   (an MCP server on standard input and output)";

pub async fn run(mut inputs: SettingInputs) -> Outcome {
    let server = agent_server::connect(&mut inputs)?;
    if !inputs.arguments.is_empty() {
        return Err(Refusal::usage(USAGE));
    }

    server.list_tools().await?;
    serve_on_standard_streams(Arc::new(server)).await.map_err(Refusal::failed)?;
    Ok(Exit::Success)
}
