use eggmail_core::BoxFuture;
use eggmail_core::futures::join_all;

#[tokio::test]
async fn joined_futures_run_together_and_keep_their_order() {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let waiting: BoxFuture<'_, u8> = Box::pin(async { receiver.await.unwrap_or(0) });
    let waking: BoxFuture<'_, u8> = Box::pin(async {
        tokio::task::yield_now().await;
        sender.send(1).map_or(0, |()| 2)
    });
    assert_eq!(join_all([waiting, waking]).await, [1, 2]);
    assert!(join_all::<u8>([]).await.is_empty());
}
