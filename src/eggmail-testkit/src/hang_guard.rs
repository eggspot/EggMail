use std::sync::mpsc;
use std::thread;
use std::time::Duration;

pub fn finishes_within_a_minute<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    finishes_within(Duration::from_secs(60), work)
}

pub fn finishes_within<T: Send + 'static>(limit: Duration, work: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, receiver) = mpsc::channel();
    let worker = thread::spawn(move || {
        let result = work();
        let _ = sender.send(());
        result
    });
    if let Err(mpsc::RecvTimeoutError::Timeout) = receiver.recv_timeout(limit) {
        panic!("still running after {limit:?}");
    }

    match worker.join() {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}
