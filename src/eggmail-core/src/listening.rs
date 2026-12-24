use std::io;
use std::net::SocketAddr;

use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::TcpListener;

const WAITING_CONNECTIONS: i32 = 512;

pub fn listen(address: SocketAddr) -> io::Result<TcpListener> {
    let socket = Socket::new(Domain::for_address(address), Type::STREAM, Some(Protocol::TCP))?;
    if address.is_ipv6() {
        socket.set_only_v6(false)?;
    }

    if cfg!(not(windows)) {
        socket.set_reuse_address(true)?;
    }

    socket.bind(&address.into())?;
    socket.listen(WAITING_CONNECTIONS)?;
    socket.set_nonblocking(true)?;
    TcpListener::from_std(socket.into())
}
