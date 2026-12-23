use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use memchr::memmem;
use tokio::io::{AsyncReadExt, AsyncWriteExt, copy};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, JoinSet};

use crate::remote_server::ACCEPTED;

const ATTEMPTS_TO_LISTEN_AGAIN: usize = 200;

type Target = Arc<Mutex<(String, u16)>>;

struct Faults {
    loses_answer: Box<dyn Fn() -> bool + Send + Sync>,
    lost_answers: AtomicUsize,
    turns_away: AtomicBool,
}

pub struct TcpProxy {
    address: SocketAddr,
    target: Target,
    faults: Arc<Faults>,
    relay: Option<(oneshot::Sender<()>, JoinHandle<()>)>,
}

impl TcpProxy {
    pub async fn start(target: (String, u16)) -> Self {
        Self::losing_answers(target, || false).await
    }

    pub async fn losing_answers(
        target: (String, u16),
        loses_answer: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Self {
        let faults = Faults {
            loses_answer: Box::new(loses_answer),
            lost_answers: AtomicUsize::new(0),
            turns_away: AtomicBool::new(false),
        };
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.expect("the proxy listens");
        let address = listener.local_addr().expect("the listener has an address");
        let target = Arc::new(Mutex::new(target));
        let mut proxy = Self { address, target, faults: Arc::new(faults), relay: None };
        proxy.relay_from(listener);
        proxy
    }

    pub fn port(&self) -> u16 {
        self.address.port()
    }

    pub fn lead_to(&self, target: (String, u16)) {
        *self.target.lock().unwrap_or_else(PoisonError::into_inner) = target;
    }

    pub fn lost_answers(&self) -> usize {
        self.faults.lost_answers.load(Ordering::SeqCst)
    }

    pub fn turn_connections_away(&self) {
        self.faults.turns_away.store(true, Ordering::SeqCst);
    }

    pub fn take_connections(&self) {
        self.faults.turns_away.store(false, Ordering::SeqCst);
    }

    pub async fn cut(&mut self) {
        if let Some((stop, relay)) = self.relay.take() {
            let _ = stop.send(());
            relay.await.expect("the proxy stops");
        }
    }

    pub async fn restore(&mut self) {
        for _ in 0..ATTEMPTS_TO_LISTEN_AGAIN {
            if let Ok(listener) = TcpListener::bind(self.address).await {
                self.relay_from(listener);
                return;
            }

            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        panic!("the proxy cannot listen on {} again", self.address);
    }

    fn relay_from(&mut self, listener: TcpListener) {
        let (stop, stopped) = oneshot::channel();
        let relay = relay(listener, Arc::clone(&self.target), Arc::clone(&self.faults), stopped);
        self.relay = Some((stop, tokio::spawn(relay)));
    }
}

async fn relay(
    listener: TcpListener,
    target: Target,
    faults: Arc<Faults>,
    mut stopped: oneshot::Receiver<()>,
) {
    let mut links = JoinSet::new();
    loop {
        tokio::select! {
            _ = &mut stopped => break,
            accepted = listener.accept() => {
                if let Ok((client, _)) = accepted {
                    let target = target.lock().unwrap_or_else(PoisonError::into_inner).clone();
                    links.spawn(link(client, target, Arc::clone(&faults)));
                }
            }
            Some(_) = links.join_next() => {}
        }
    }

    drop(listener);
    links.shutdown().await;
}

async fn link(client: TcpStream, target: (String, u16), faults: Arc<Faults>) {
    if faults.turns_away.load(Ordering::SeqCst) {
        return;
    }

    if let Ok(server) = TcpStream::connect((target.0.as_str(), target.1)).await {
        let (from_client, to_client) = client.into_split();
        let (from_server, to_server) = server.into_split();
        let _ = tokio::try_join!(forward(from_client, to_server), answer(from_server, to_client, &faults));
    }
}

async fn forward(mut from: OwnedReadHalf, mut to: OwnedWriteHalf) -> io::Result<()> {
    copy(&mut from, &mut to).await?;
    to.shutdown().await
}

async fn answer(mut from: OwnedReadHalf, mut to: OwnedWriteHalf, faults: &Faults) -> io::Result<()> {
    let mut chunk = vec![0; 16 * 1024];
    loop {
        let length = from.read(&mut chunk).await?;
        if length == 0 {
            return to.shutdown().await;
        }

        let is_an_acceptance = memmem::find(&chunk[..length], ACCEPTED.as_bytes()).is_some();
        if is_an_acceptance && (faults.loses_answer)() {
            faults.lost_answers.fetch_add(1, Ordering::SeqCst);
            return Err(io::ErrorKind::ConnectionAborted.into());
        }

        to.write_all(&chunk[..length]).await?;
    }
}
