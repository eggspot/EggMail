use eggmail_core::metrics::Description;
use tokio::runtime::Handle;

use crate::metric_catalog::{ObservedMetric, single};

const WORKERS: Description = Description {
    name: "mta.runtime.workers",
    unit: "{thread}",
    help: "Threads that run the server's asynchronous work",
    labels: &[],
};
const TASKS: Description = Description {
    name: "mta.runtime.tasks",
    unit: "{task}",
    help: "Asynchronous tasks that have not finished (connections, deliveries, background work)",
    labels: &[],
};
const WAITING_TASKS: Description = Description {
    name: "mta.runtime.tasks.waiting",
    unit: "{task}",
    help: "Tasks waiting in the shared queue for a worker thread; above 0 for long means the server needs more CPU",
    labels: &[],
};

pub fn of_runtime(runtime: &Handle) -> [ObservedMetric; 3] {
    let measured = |read: fn(&Handle) -> usize| {
        let runtime = runtime.clone();
        move || single(read(&runtime))
    };
    [
        ObservedMetric::gauge(WORKERS, measured(|runtime| runtime.metrics().num_workers())),
        ObservedMetric::gauge(TASKS, measured(|runtime| runtime.metrics().num_alive_tasks())),
        ObservedMetric::gauge(WAITING_TASKS, measured(|runtime| runtime.metrics().global_queue_depth())),
    ]
}
