use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::task::Poll;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

enum Slot<'a, T> {
    Running(BoxFuture<'a, T>),
    Finished(T),
}

pub async fn join_all<'a, T>(futures: impl IntoIterator<Item = BoxFuture<'a, T>>) -> Vec<T> {
    let mut slots: Vec<Slot<'a, T>> = futures.into_iter().map(Slot::Running).collect();
    poll_fn(|context| {
        let mut all_finished = true;
        for slot in &mut slots {
            if let Slot::Running(future) = slot {
                match future.as_mut().poll(context) {
                    Poll::Ready(value) => *slot = Slot::Finished(value),
                    Poll::Pending => all_finished = false,
                }
            }
        }

        if all_finished { Poll::Ready(()) } else { Poll::Pending }
    })
    .await;
    slots
        .into_iter()
        .filter_map(|slot| match slot {
            Slot::Finished(value) => Some(value),
            Slot::Running(_) => None,
        })
        .collect()
}
