use std::sync::Arc;

use eggmail_server::protection::virus_scan::VirusScanner;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use crate::settings_rig::valid;
use crate::stores::TestStore;

pub(crate) const VIRUS: &str = "this text is a test virus";
const COMMAND: &[u8] = b"zINSTREAM\0";

pub(crate) async fn virus_scanner(store: &TestStore, settings: &[(&str, &str)]) -> Arc<VirusScanner> {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
    let address = listener.local_addr().expect("the listener has an address").to_string();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(answer(stream));
        }
    });
    scanner_at(store, &address, settings)
}

pub(crate) fn scanner_at(store: &TestStore, address: &str, settings: &[(&str, &str)]) -> Arc<VirusScanner> {
    let settings = valid(&[&[("VirusScan:ClamAv:Address", address)], settings].concat());
    let scanner = VirusScanner::of_settings(&settings.virus_scan, store.clock.clone(), store.log.clone());
    Arc::new(scanner.expect("the scanner has an address"))
}

async fn answer(mut stream: TcpStream) -> Option<()> {
    let mut command = [0; COMMAND.len()];
    stream.read_exact(&mut command).await.ok()?;
    assert_eq!(command, *COMMAND);
    let mut message = Vec::new();
    loop {
        let length = stream.read_u32().await.ok()?;
        if length == 0 {
            break;
        }

        let start = message.len();
        message.resize(start + length as usize, 0);
        stream.read_exact(&mut message[start..]).await.ok()?;
    }

    let is_infected = message.windows(VIRUS.len()).any(|part| part == VIRUS.as_bytes());
    let verdict: &[u8] = if is_infected { b"stream: Test.Virus FOUND\0" } else { b"stream: OK\0" };
    stream.write_all(verdict).await.ok()
}
