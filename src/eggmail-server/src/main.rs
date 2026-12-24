use std::io::{stderr, stdout};
use std::process::ExitCode;

use eggmail_server::commands::{self, Console};
use eggmail_server::settings::layers::SettingInputs;

#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[tokio::main]
async fn main() -> ExitCode {
    let arguments = std::env::args_os().skip(1).map(|argument| argument.to_string_lossy().into_owned()).collect();
    let mut console = Console { output: &mut stdout(), error: &mut stderr() };
    commands::run(SettingInputs::of_this_process(arguments), &mut console).await.into()
}
