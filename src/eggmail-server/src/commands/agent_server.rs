use std::path::Path;
use std::sync::Arc;

use eggmail_core::NullLog;
use eggmail_http_client::{HttpClient, HttpClientOptions};
use eggmail_mcp::remote::RemoteServer;

use super::options::take_value;
use super::{Outcome, Refusal};
use crate::settings::layers::SettingInputs;
use crate::trusted_roots;

const SERVER: &str = "EGGMAIL_SERVER";
const KEY: &str = "EGGMAIL_AGENT_KEY";
const KEY_FILE: &str = "EGGMAIL_AGENT_KEY_FILE";
const NO_SERVER: &str = "Name the mail server with --server URL or EGGMAIL_SERVER, such as https://mail.example.com.";
const NO_KEY: &str = "Give the agent key in EGGMAIL_AGENT_KEY, or in a file named by --key-file or \
                      EGGMAIL_AGENT_KEY_FILE. Make one in the settings of the webmail, under AI access.";

pub(crate) fn connect(inputs: &mut SettingInputs) -> Outcome<RemoteServer> {
    let given = |name: &str| inputs.environment.get(name).filter(|value| !value.trim().is_empty()).cloned();
    let (server, key, key_file) = (given(SERVER), given(KEY), given(KEY_FILE));
    let server = take_value(&mut inputs.arguments, "--server").or(server).ok_or_else(|| Refusal::usage(NO_SERVER))?;
    let key = match (take_value(&mut inputs.arguments, "--key-file"), key, key_file) {
        (Some(file), _, _) | (None, None, Some(file)) => read_key(Path::new(&file))?,
        (None, Some(key), _) => key,
        (None, None, None) => return Err(Refusal::usage(NO_KEY)),
    };
    Ok(RemoteServer::new(http_client()?, &server, &key)?)
}

pub(super) fn http_client() -> Outcome<HttpClient> {
    let trusted_roots = Arc::unwrap_or_clone(trusted_roots::load(&NullLog));
    let http = HttpClient::start(trusted_roots, HttpClientOptions::default());
    http.map_err(|error| Refusal::failed(error.to_string()))
}

fn read_key(file: &Path) -> Outcome<String> {
    let unreadable = |error| Refusal::usage(format!("The key file {} cannot be read: {error}.", file.display()));
    std::fs::read_to_string(file).map_err(unreadable)
}
