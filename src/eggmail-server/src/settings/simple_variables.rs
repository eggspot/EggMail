use std::net::IpAddr;

use eggmail_core::EmailAddress;
use eggmail_core::email_address::normalize_domain;
use eggmail_storage::connection_string::ConnectionString;

use super::layers::{Environment, HOST_NAME_KEY};
use super::tls::known_directory;

pub struct SimpleVariable {
    pub name: &'static str,
    pub meaning: &'static str,
    pub keys: &'static [&'static str],
}

const DATABASE_FORMS: &str = "Use Host=db.example.com;Database=eggmail;Username=eggmail;Password=... or \
                              postgres://user:password@db.example.com/eggmail (percent-encode special characters in \
                              the password of a URL; sslmode is disable, prefer, require, verify-ca or verify-full).";

pub const SIMPLE_VARIABLES: [SimpleVariable; 15] = [
    SimpleVariable {
        name: "EGGMAIL_HOSTNAME",
        meaning: "Name of this server in SMTP greetings (HELO/EHLO) and message ids, in the first-run certificate and \
                  the ACME certificate (the dashboard serves the same certificate)",
        keys: &["Hostname", "Acme:Domains"],
    },
    SimpleVariable {
        name: "EGGMAIL_ACME_EMAIL",
        meaning: "Contact for the ACME account; with EGGMAIL_HOSTNAME it turns ACME on",
        keys: &["Acme:Enabled", "Acme:Email", "Acme:Domains"],
    },
    SimpleVariable {
        name: "EGGMAIL_ACME_STAGING",
        meaning: "true: order from the Let's Encrypt staging CA (certificates are not trusted by clients); use while \
                  testing",
        keys: &["Acme:Directory"],
    },
    SimpleVariable {
        name: "EGGMAIL_ACME_DIRECTORY",
        meaning: "ACME directory URL (or a name such as ZeroSsl) of any other CA",
        keys: &["Acme:Directory"],
    },
    SimpleVariable {
        name: "CLOUDFLARE_API_TOKEN",
        meaning: "Cloudflare API token with DNS edit rights; selects the DNS-01 challenge (wildcard names, no inbound \
                  port 80)",
        keys: &["Acme:CloudflareApiToken", "Acme:Challenge"],
    },
    SimpleVariable {
        name: "CLOUDFLARE_API_TOKEN_FILE",
        meaning: "The same token read from a file (a mounted secret)",
        keys: &["Acme:CloudflareApiTokenFile", "Acme:Challenge"],
    },
    SimpleVariable {
        name: "EGGMAIL_ADMIN_USER",
        meaning: "User name of the first dashboard administrator (default admin)",
        keys: &["Dashboard:BootstrapAdminUser"],
    },
    SimpleVariable {
        name: "EGGMAIL_ADMIN_PASSWORD",
        meaning: "Password of the first dashboard administrator; without it (and without the file form) the server \
                  generates one and prints it once",
        keys: &["Dashboard:BootstrapAdminPassword"],
    },
    SimpleVariable {
        name: "EGGMAIL_ADMIN_PASSWORD_FILE",
        meaning: "The same password read from a file (a mounted secret); preferred to the plain form",
        keys: &["Dashboard:BootstrapAdminPasswordFile"],
    },
    SimpleVariable {
        name: "EGGMAIL_DOMAINS",
        meaning: "Sending domains to register at start, separated by commas",
        keys: &["Domains:Bootstrap"],
    },
    SimpleVariable {
        name: "EGGMAIL_DATABASE",
        meaning: "PostgreSQL connection string (Host=...;Username=... or a postgres:// URL): one variable switches \
                  from SQLite to PostgreSQL",
        keys: &["Storage:Backend", "Storage:Postgres:RuntimeConnectionString"],
    },
    SimpleVariable {
        name: "EGGMAIL_RELAY",
        meaning: "host:port of a smarthost used when direct delivery fails (optional)",
        keys: &["Delivery:Relay:Address"],
    },
    SimpleVariable {
        name: "EGGMAIL_RELAY_USER",
        meaning: "Login on that relay",
        keys: &["Delivery:Relay:User"],
    },
    SimpleVariable {
        name: "EGGMAIL_RELAY_PASSWORD",
        meaning: "Password on that relay",
        keys: &["Delivery:Relay:Password"],
    },
    SimpleVariable {
        name: "EGGMAIL_RELAY_PASSWORD_FILE",
        meaning: "The same password read from a file (a mounted secret)",
        keys: &["Delivery:Relay:PasswordFile"],
    },
];

#[derive(Debug, Default)]
pub struct SimpleVariables {
    pub values: Vec<(String, String)>,
    pub problems: Vec<String>,
}

pub fn translate(environment: &Environment) -> SimpleVariables {
    let mut translation = Translation { environment, result: SimpleVariables::default() };
    let host_name = translation.host_name();
    translation.acme_account(host_name.as_deref());
    translation.acme_directory();
    translation.cloudflare();
    translation.administrator();
    translation.domains();
    translation.database();
    translation.relay();
    translation.result
}

struct Translation<'e> {
    environment: &'e Environment,
    result: SimpleVariables,
}

impl<'e> Translation<'e> {
    fn read(&self, name: &str) -> Option<&'e str> {
        self.environment.get(name).map(|value| value.trim()).filter(|value| !value.is_empty())
    }

    fn set(&mut self, key: &str, value: &str) {
        self.result.values.push((key.to_owned(), value.to_owned()));
    }

    fn refuse(&mut self, problem: &str) {
        self.result.problems.push(problem.to_owned());
    }

    fn host_name(&mut self) -> Option<String> {
        let name = normalize_host_name(self.read("EGGMAIL_HOSTNAME")?);
        match &name {
            Some(name) => self.set(HOST_NAME_KEY, name),
            None => self.refuse(
                "EGGMAIL_HOSTNAME is not a host name. Use the DNS name of this server, for example mail.example.com \
                 (no http://, no port, no IP address).",
            ),
        }

        name
    }

    fn acme_account(&mut self, host_name: Option<&str>) {
        let Some(email) = self.read("EGGMAIL_ACME_EMAIL") else {
            return;
        };
        if !is_contact_address(email) {
            self.refuse(
                "EGGMAIL_ACME_EMAIL is not an email address. Use the contact address for the certificate account, for \
                 example admin@example.com.",
            );
        } else if self.read("EGGMAIL_HOSTNAME").is_none() {
            self.refuse(
                "EGGMAIL_ACME_EMAIL needs EGGMAIL_HOSTNAME: the certificate is ordered for that name. Set both \
                 (EGGMAIL_HOSTNAME=mail.example.com), or remove EGGMAIL_ACME_EMAIL to keep the self-signed certificate.",
            );
        } else if let Some(host_name) = host_name {
            if host_name.contains('.') {
                self.set("Acme:Enabled", "true");
                self.set("Acme:Email", email);
                self.set("Acme:Domains", host_name);
            } else {
                self.refuse(
                    "EGGMAIL_HOSTNAME has no dot: a certificate authority only issues for a fully qualified name such \
                     as mail.example.com.",
                );
            }
        }
    }

    fn acme_directory(&mut self) {
        let directory = self.read("EGGMAIL_ACME_DIRECTORY");
        let uses_staging = match self.read("EGGMAIL_ACME_STAGING").map(str::to_ascii_lowercase).as_deref() {
            None | Some("false") => false,
            Some("true") => true,
            Some(_) => {
                self.refuse("EGGMAIL_ACME_STAGING must be true or false.");
                false
            }
        };
        match directory {
            Some(_) if uses_staging => self.refuse(
                "EGGMAIL_ACME_STAGING=true and EGGMAIL_ACME_DIRECTORY name two different CAs. Set only one of them.",
            ),
            None if uses_staging => self.set("Acme:Directory", "LetsEncryptStaging"),
            Some(directory) if known_directory(directory).is_some() => self.set("Acme:Directory", directory),
            Some(_) => self.refuse(
                "EGGMAIL_ACME_DIRECTORY is neither an http(s) URL nor a known CA name (LetsEncrypt, \
                 LetsEncryptStaging, ZeroSsl). Use the directory URL of your CA, for example \
                 https://acme-v02.api.letsencrypt.org/directory.",
            ),
            None => {}
        }
    }

    fn cloudflare(&mut self) {
        match (self.read("CLOUDFLARE_API_TOKEN"), self.read("CLOUDFLARE_API_TOKEN_FILE")) {
            (None, None) => return,
            (Some(_), Some(_)) => {
                self.refuse("CLOUDFLARE_API_TOKEN and CLOUDFLARE_API_TOKEN_FILE are both set. Set only one.");
                return;
            }
            (Some(token), None) => self.set("Acme:CloudflareApiToken", token),
            (None, Some(file)) => self.set("Acme:CloudflareApiTokenFile", file),
        }

        self.set("Acme:Challenge", "Dns01");
    }

    fn administrator(&mut self) {
        for (name, key) in [
            ("EGGMAIL_ADMIN_USER", "Dashboard:BootstrapAdminUser"),
            ("EGGMAIL_ADMIN_PASSWORD", "Dashboard:BootstrapAdminPassword"),
            ("EGGMAIL_ADMIN_PASSWORD_FILE", "Dashboard:BootstrapAdminPasswordFile"),
        ] {
            if let Some(value) = self.read(name) {
                self.set(key, value);
            }
        }
    }

    fn domains(&mut self) {
        let Some(text) = self.read("EGGMAIL_DOMAINS") else {
            return;
        };
        let mut names: Vec<String> = Vec::new();
        for name in text.split(|c: char| matches!(c, ',' | ';') || c.is_whitespace()).filter(|name| !name.is_empty()) {
            let name = name.trim_end_matches('.').to_lowercase();
            if !names.contains(&name) {
                names.push(name);
            }
        }

        let is_domain = |name: &String| name.contains('.') && !name.contains(['@', '/', ':']);
        match names.iter().position(|name| !is_domain(name)) {
            None if !names.is_empty() => self.set("Domains:Bootstrap", &names.join(",")),
            position => {
                let place = position.map_or(".".to_owned(), |index| format!("; check entry {}.", index + 1));
                self.refuse(&format!(
                    "EGGMAIL_DOMAINS must list sending domains such as example.com, separated by commas (not addresses \
                     or URLs){place}"
                ));
            }
        }
    }

    fn database(&mut self) {
        let Some(connection) = self.read("EGGMAIL_DATABASE") else {
            return;
        };
        match database_problem(connection) {
            Some(problem) => self.refuse(&format!("EGGMAIL_DATABASE: {problem}")),
            None => {
                self.set("Storage:Backend", "Postgres");
                self.set("Storage:Postgres:RuntimeConnectionString", connection);
            }
        }
    }

    fn relay(&mut self) {
        let user = self.read("EGGMAIL_RELAY_USER");
        let password = self.read("EGGMAIL_RELAY_PASSWORD");
        let password_file = self.read("EGGMAIL_RELAY_PASSWORD_FILE");
        let Some(address) = self.read("EGGMAIL_RELAY") else {
            if user.or(password).or(password_file).is_some() {
                self.refuse(
                    "EGGMAIL_RELAY_USER / EGGMAIL_RELAY_PASSWORD(_FILE) are set without EGGMAIL_RELAY. Set \
                     EGGMAIL_RELAY=host:port, or remove the login variables.",
                );
            }

            return;
        };
        match relay_problem(address) {
            Some(problem) => self.refuse(&format!("EGGMAIL_RELAY: {problem}")),
            None => self.set("Delivery:Relay:Address", address),
        }

        match (user, password, password_file) {
            (None, None, None) => {}
            (_, Some(_), Some(_)) => {
                self.refuse("EGGMAIL_RELAY_PASSWORD and EGGMAIL_RELAY_PASSWORD_FILE are both set. Set only one.");
            }
            (None, _, _) => self.refuse(
                "EGGMAIL_RELAY_PASSWORD(_FILE) needs EGGMAIL_RELAY_USER (the login the password belongs to).",
            ),
            (Some(_), None, None) => {
                self.refuse("EGGMAIL_RELAY_USER needs EGGMAIL_RELAY_PASSWORD or EGGMAIL_RELAY_PASSWORD_FILE.");
            }
            (Some(user), Some(password), None) => {
                self.set("Delivery:Relay:User", user);
                self.set("Delivery:Relay:Password", password);
            }
            (Some(user), None, Some(file)) => {
                self.set("Delivery:Relay:User", user);
                self.set("Delivery:Relay:PasswordFile", file);
            }
        }
    }
}

pub fn normalize_host_name(text: &str) -> Option<String> {
    let name = normalize_domain(text.trim().trim_end_matches('.'), true)?;
    let is_name = !name.starts_with('[') && name.parse::<IpAddr>().is_err();
    is_name.then(|| name.into_owned())
}

pub fn relay_problem(address: &str) -> Option<&'static str> {
    let port_of = |port: &str| port.bytes().all(|byte| byte.is_ascii_digit()).then(|| port.parse::<u16>().ok());
    let Some((host, _)) = address
        .rsplit_once(':')
        .filter(|(host, port)| !host.is_empty() && port_of(port).flatten().is_some_and(|port| port > 0))
    else {
        return Some(
            "not host:port. Use for example smtp.relay.example:587 (the login goes in EGGMAIL_RELAY_USER and \
             EGGMAIL_RELAY_PASSWORD_FILE, not in this value).",
        );
    };
    let is_numeric = |label: &str| label.bytes().all(|byte| byte.is_ascii_digit());
    let is_host = normalize_host_name(host).is_some_and(|name| !name.rsplit('.').next().is_some_and(is_numeric));
    (!is_host).then_some(
        "the host is not a host name. Use a name such as smtp.relay.example, not an IP address or a URL (a login goes \
         in EGGMAIL_RELAY_USER and EGGMAIL_RELAY_PASSWORD_FILE): the name is looked up in DNS and its certificate is \
         checked.",
    )
}

pub fn database_problem(connection: &str) -> Option<String> {
    let Ok(connection) = ConnectionString::parse(connection) else {
        return Some(format!("not a valid PostgreSQL connection string. {DATABASE_FORMS}"));
    };
    if !connection.names_a_server() {
        return Some(format!("no host. {DATABASE_FORMS}"));
    }

    let has_user = connection.user().is_some_and(|user| !user.trim().is_empty());
    (!has_user).then(|| "no user. Add Username=... (or user:password@ in the URL).".to_owned())
}

fn is_contact_address(text: &str) -> bool {
    EmailAddress::parse(text, true).is_ok_and(|address| !address.is_address_literal() && address.domain().contains('.'))
}
