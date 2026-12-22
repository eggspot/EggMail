use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, JoinSet};

const ATTEMPTS_TO_LISTEN_AGAIN: usize = 200;

pub struct TcpProxy {
    address: SocketAddr,
    target: (String, u16),
    relay: Option<(oneshot::Sender<()>, JoinHandle<()>)>,
}

impl TcpProxy {
    pub async fn start(target: (String, u16)) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.expect("the proxy listens");
        let address = listener.local_addr().expect("the listener has an address");
        let mut proxy = Self { address, target, relay: None };
        proxy.relay_from(listener);
        proxy
    }

    pub fn port(&self) -> u16 {
        self.address.port()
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
        self.relay = Some((stop, tokio::spawn(relay(listener, self.target.clone(), stopped))));
    }
}

async fn relay(listener: TcpListener, target: (String, u16), mut stopped: oneshot::Receiver<()>) {
    let mut links = JoinSet::new();
    loop {
        tokio::select! {
            _ = &mut stopped => break,
            accepted = listener.accept() => {
                if let Ok((client, _)) = accepted {
                    links.spawn(link(client, target.clone()));
                }
            }
            Some(_) = links.join_next() => {}
        }
    }

    drop(listener);
    links.shutdown().await;
}

async fn link(mut client: TcpStream, target: (String, u16)) {
    if let Ok(mut server) = TcpStream::connect((target.0.as_str(), target.1)).await {
        let _ = copy_bidirectional(&mut client, &mut server).await;
    }
}
