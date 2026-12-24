use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    eggmail_bench::program::run_tools(std::env::args().skip(1).collect()).await
}
