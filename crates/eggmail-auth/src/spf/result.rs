use std::net::IpAddr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum SpfStatus {
    #[default]
    None,
    Neutral,
    Pass,
    Fail,
    SoftFail,
    TempError,
    PermError,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum SpfIdentity {
    #[default]
    MailFrom,
    Helo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpfRequest {
    pub client_ip: IpAddr,
    pub domain: String,
    pub sender: String,
    pub helo_domain: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SpfResult {
    pub status: SpfStatus,
    pub domain: String,
    pub matched_mechanism: Option<String>,
    pub explanation: Option<String>,
    pub reason: Option<String>,
    pub lookup_count: usize,
    pub void_lookup_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SpfSessionResult {
    pub helo: SpfResult,
    pub mail_from: Option<SpfResult>,
}

impl SpfStatus {
    pub const ALL: [Self; 7] = [
        Self::None,
        Self::Neutral,
        Self::Pass,
        Self::Fail,
        Self::SoftFail,
        Self::TempError,
        Self::PermError,
    ];

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.name().eq_ignore_ascii_case(name))
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Neutral => "neutral",
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::SoftFail => "softfail",
            Self::TempError => "temperror",
            Self::PermError => "permerror",
        }
    }
}

impl SpfRequest {
    pub fn for_mail_from(client_ip: IpAddr, helo_domain: &str, mail_from: &str) -> Self {
        if mail_from.is_empty() {
            return Self::for_helo(client_ip, helo_domain);
        }

        let (domain, sender) = match mail_from.rsplit_once('@') {
            Some((_, domain)) => (domain, mail_from.to_owned()),
            None => (mail_from, format!("postmaster@{mail_from}")),
        };
        Self { client_ip, domain: domain.to_owned(), sender, helo_domain: helo_domain.to_owned() }
    }

    pub fn for_helo(client_ip: IpAddr, helo_domain: &str) -> Self {
        Self {
            client_ip,
            domain: helo_domain.to_owned(),
            sender: format!("postmaster@{helo_domain}"),
            helo_domain: helo_domain.to_owned(),
        }
    }
}

impl SpfSessionResult {
    pub fn effective(&self) -> &SpfResult {
        self.mail_from.as_ref().unwrap_or(&self.helo)
    }
}
