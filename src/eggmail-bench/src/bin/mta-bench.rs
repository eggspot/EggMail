use std::process::ExitCode;

use eggmail_bench::measure::without_heap_counter;
use eggmail_bench::program::run_bench;

#[tokio::main]
async fn main() -> ExitCode {
    run_bench(std::env::args().skip(1).collect(), without_heap_counter).await
}
