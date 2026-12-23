use std::panic;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use tokio::runtime::{Builder, Runtime};

const WORKER: &str = "fuzz-worker";

static PANICS_IN_TASKS: AtomicUsize = AtomicUsize::new(0);
static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    count_panics_in_tasks();
    Builder::new_multi_thread().worker_threads(2).thread_name(WORKER).enable_all().build().expect("a runtime")
});

fn count_panics_in_tasks() {
    let report = panic::take_hook();
    panic::set_hook(Box::new(move |panic| {
        if thread::current().name() == Some(WORKER) {
            PANICS_IN_TASKS.fetch_add(1, Ordering::SeqCst);
        }

        report(panic);
    }));
}

pub(crate) fn wait_for<T>(work: impl Future<Output = T>) -> T {
    RUNTIME.block_on(work)
}

pub(crate) fn panics_in_tasks() -> usize {
    PANICS_IN_TASKS.load(Ordering::SeqCst)
}
