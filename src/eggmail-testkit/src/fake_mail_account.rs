use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rustls::ServerConfig;
use rustls::crypto::aws_lc_rs::default_provider;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;

use crate::localhost_tls::LocalhostTls;

const DATE: &str = "05-Mar-2019 12:34:56 +0000";

#[derive(Debug, Clone)]
pub struct AccountMessage {
    pub uid: u32,
    pub flags: String,
    pub received: String,
    pub raw: String,
    pub claimed_size: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct AccountFolder {
    pub name: String,
    pub attributes: String,
    pub uid_validity: u32,
    pub messages: Vec<AccountMessage>,
}

#[derive(Debug, Default)]
struct Account {
    capabilities: String,
    sign_in: String,
    refusal: String,
    folders: Vec<AccountFolder>,
    commands: Vec<String>,
    downloads: Vec<String>,
    downloads_before_a_break: Option<usize>,
}

pub struct FakeMailAccount {
    pub address: SocketAddr,
    account: Arc<Mutex<Account>>,
    accept_loop: JoinHandle<()>,
}

impl AccountMessage {
    pub fn new(uid: u32, flags: &str, raw: &str) -> Self {
        Self {
            uid,
            flags: flags.to_owned(),
            received: DATE.to_owned(),
            raw: raw.to_owned(),
            claimed_size: None,
        }
    }
}

impl AccountFolder {
    pub fn new(name: &str, attributes: &str, messages: Vec<AccountMessage>) -> Self {
        Self { name: name.to_owned(), attributes: attributes.to_owned(), uid_validity: 1, messages }
    }
}

impl FakeMailAccount {
    pub async fn start(folders: Vec<AccountFolder>) -> Self {
        Self::listening(folders, true).await
    }

    pub async fn start_unencrypted(folders: Vec<AccountFolder>) -> Self {
        Self::listening(folders, false).await
    }

    async fn listening(folders: Vec<AccountFolder>, is_encrypted: bool) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.expect("a free port");
        let address = listener.local_addr().expect("a bound address");
        let account = Arc::new(Mutex::new(Account {
            capabilities: "SASL-IR AUTH=PLAIN AUTH=XOAUTH2 STARTTLS ID".to_owned(),
            sign_in: "LOGIN \"lan\" \"secret\"".to_owned(),
            refusal: "NO [AUTHENTICATIONFAILED] Invalid credentials".to_owned(),
            folders,
            ..Account::default()
        }));
        let shared = Arc::clone(&account);
        let accept_loop = tokio::spawn(async move {
            let mut conversations = JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                conversations.spawn(converse(Arc::clone(&shared), stream, is_encrypted));
            }
        });
        Self { address, account, accept_loop }
    }

    fn lock(&self) -> MutexGuard<'_, Account> {
        self.account.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn change(&self, change: impl FnOnce(&mut Vec<AccountFolder>)) {
        change(&mut self.lock().folders);
    }

    pub fn offer(&self, capabilities: &str) {
        capabilities.clone_into(&mut self.lock().capabilities);
    }

    pub fn accept_only(&self, sign_in: &str) {
        sign_in.clone_into(&mut self.lock().sign_in);
    }

    pub fn refuse_with(&self, refusal: &str) {
        refusal.clone_into(&mut self.lock().refusal);
    }

    pub fn break_after(&self, downloads: usize) {
        self.lock().downloads_before_a_break = Some(downloads);
    }

    pub fn commands(&self) -> Vec<String> {
        self.lock().commands.clone()
    }

    pub fn downloads(&self) -> Vec<String> {
        self.lock().downloads.clone()
    }
}

impl Drop for FakeMailAccount {
    fn drop(&mut self) {
        self.accept_loop.abort();
    }
}

impl Account {
    fn answer(&mut self, opened: &mut Option<String>, tag: &str, command: &str) -> Vec<u8> {
        self.commands.push(command.to_owned());
        let mut words = command.splitn(3, ' ');
        let done = format!("{tag} OK done\r\n");
        match words.next().unwrap_or_default() {
            "CAPABILITY" => format!("* CAPABILITY IMAP4rev1 {}\r\n{done}", self.capabilities).into(),
            "LOGIN" | "AUTHENTICATE" if command == self.sign_in => done.into(),
            "LOGIN" | "AUTHENTICATE" => format!("{tag} {}\r\n", self.refusal).into(),
            "LIST" => {
                let line = |folder: &AccountFolder| {
                    format!("* LIST ({}) \"/\" \"{}\"\r\n", folder.attributes, folder.name)
                };
                let lines: String = self.folders.iter().map(line).collect();
                format!("{lines}{done}").into()
            }
            "EXAMINE" => {
                let name = command["EXAMINE ".len()..].trim_matches('"').to_owned();
                let Some(folder) = self.folders.iter().find(|folder| folder.name == name) else {
                    return format!("{tag} NO no such folder\r\n").into();
                };
                *opened = Some(name);
                format!(
                    "* {} EXISTS\r\n* OK [UIDVALIDITY {}] valid\r\n{done}",
                    folder.messages.len(),
                    folder.uid_validity
                )
                .into()
            }
            "UID" => self.answer_about_messages(opened.as_deref(), command, &done),
            "ID" | "LOGOUT" => done.into(),
            _ => format!("{tag} BAD unknown command\r\n").into(),
        }
    }

    fn answer_about_messages(&mut self, opened: Option<&str>, command: &str, done: &str) -> Vec<u8> {
        let folder = self.folders.iter().find(|folder| Some(folder.name.as_str()) == opened);
        let folder = folder.expect("a folder is open");
        let mut words = command.split(' ').skip(1);
        if words.next() == Some("SEARCH") {
            let wanted = words.nth(1).expect("a range of numbers");
            let uids: Vec<_> = folder.messages.iter().map(|message| message.uid).collect();
            let last = uids.last().copied();
            let found = uids.iter().filter(|uid| contains(wanted, **uid) || Some(**uid) == last);
            let found: String = found.map(|uid| format!(" {uid}")).collect();
            return format!("* SEARCH{found}\r\n{done}").into();
        }

        let wanted = words.next().expect("the numbers of the messages");
        let is_download = command.ends_with("(UID BODY.PEEK[])");
        let mut answer = Vec::new();
        for (position, message) in folder.messages.iter().enumerate() {
            if !contains(wanted, message.uid) {
                continue;
            }

            let AccountMessage { uid, flags, received, raw, claimed_size } = message;
            let line = if is_download {
                self.downloads.push(format!("{} {uid}", folder.name));
                format!("* {} FETCH (UID {uid} BODY[] {{{}}}\r\n{raw})\r\n", position + 1, raw.len())
            } else {
                let header = raw.lines().find(|line| line.starts_with("Message-ID:")).unwrap_or_default();
                let header = format!("{header}\r\n\r\n");
                format!(
                    "* {} FETCH (UID {uid} RFC822.SIZE {} FLAGS ({flags}) INTERNALDATE \"{received}\" \
                     BODY[HEADER.FIELDS (MESSAGE-ID)] {{{}}}\r\n{header})\r\n",
                    position + 1,
                    claimed_size.unwrap_or(raw.len()),
                    header.len()
                )
            };
            answer.extend_from_slice(line.as_bytes());
        }

        answer.extend_from_slice(done.as_bytes());
        answer
    }

    fn breaks_now(&mut self) -> bool {
        let is_reached = self.downloads_before_a_break.is_some_and(|count| self.downloads.len() >= count);
        if is_reached {
            self.downloads_before_a_break = None;
        }

        is_reached
    }
}

fn contains(set: &str, uid: u32) -> bool {
    set.split(',').any(|run| {
        let (first, last) = run.split_once(':').unwrap_or((run, run));
        let last = if last == "*" { u32::MAX } else { last.parse().expect("a number") };
        (first.parse().expect("a number")..=last).contains(&uid)
    })
}

enum Stream {
    Plain(TcpStream),
    Encrypted(Box<TlsStream<TcpStream>>),
}

impl Stream {
    async fn encrypted(self) -> io::Result<Self> {
        let Self::Plain(stream) = self else {
            return Ok(self);
        };
        let config = ServerConfig::builder_with_provider(Arc::new(default_provider()))
            .with_safe_default_protocol_versions()
            .expect("supported protocol versions")
            .with_no_client_auth()
            .with_cert_resolver(LocalhostTls::shared().server_certificates());
        let stream = TlsAcceptor::from(Arc::new(config)).accept(stream).await?;
        Ok(Self::Encrypted(Box::new(stream)))
    }

    async fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::Plain(stream) => stream.write_all(bytes).await,
            Self::Encrypted(stream) => {
                stream.write_all(bytes).await?;
                stream.flush().await
            }
        }
    }

    async fn line(&mut self, unread: &mut Vec<u8>) -> io::Result<String> {
        loop {
            if let Some(end) = memchr::memmem::find(unread, b"\r\n") {
                let line: Vec<u8> = unread.drain(..end + 2).collect();
                return Ok(String::from_utf8_lossy(&line[..end]).into_owned());
            }

            let length = match self {
                Self::Plain(stream) => stream.read_buf(unread).await?,
                Self::Encrypted(stream) => stream.read_buf(unread).await?,
            };
            if length == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
    }
}

async fn converse(account: Arc<Mutex<Account>>, stream: TcpStream, is_encrypted: bool) -> io::Result<()> {
    let mut stream = Stream::Plain(stream);
    if is_encrypted {
        stream = stream.encrypted().await?;
    }

    stream.send(b"* OK ready\r\n").await?;
    let (mut unread, mut opened) = (Vec::new(), None);
    loop {
        let line = stream.line(&mut unread).await?;
        let (tag, command) = line.split_once(' ').unwrap_or((&line, ""));
        if command == "STARTTLS" {
            stream.send(format!("{tag} OK begin\r\n").as_bytes()).await?;
            stream = stream.encrypted().await?;
            continue;
        }

        let (answer, breaks_now) = {
            let mut account = account.lock().unwrap_or_else(PoisonError::into_inner);
            (account.answer(&mut opened, tag, command), account.breaks_now())
        };
        if breaks_now {
            return Ok(());
        }

        stream.send(&answer).await?;
    }
}
