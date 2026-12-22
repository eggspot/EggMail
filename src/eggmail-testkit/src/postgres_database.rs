use std::collections::BTreeMap;
use std::env;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use tokio_postgres::{Client, Config, NoTls};
use uuid::Uuid;

const SERVER: &str = "EGGMAIL_TEST_POSTGRES";

pub struct PostgresRole {
    pub name: String,
    password: String,
}

pub struct PostgresDatabase {
    server: BTreeMap<String, String>,
    name: String,
    roles: Mutex<Vec<String>>,
}

impl PostgresDatabase {
    pub async fn create() -> Option<Self> {
        let Ok(server) = env::var(SERVER) else {
            assert!(env::var_os("CI").is_none(), "{SERVER} must name a PostgreSQL server on CI");
            return None;
        };
        let database = Self {
            server: settings_of(&server),
            name: format!("eggmail_test_{}", Uuid::new_v4().simple()),
            roles: Mutex::default(),
        };
        database.run_on_server(&format!("CREATE DATABASE {}", database.name)).await;
        Some(database)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn connection_string(&self) -> String {
        self.connection_string_with(&[])
    }

    pub fn connection_string_with(&self, changes: &[(&str, &str)]) -> String {
        let mut settings = self.server.clone();
        settings.insert("database".to_owned(), self.name.clone());
        for (name, value) in changes {
            settings.insert((*name).to_owned(), (*value).to_owned());
        }

        let settings: Vec<String> = settings.iter().map(|(name, value)| format!("{name}={value}")).collect();
        settings.join(";")
    }

    pub async fn add_role(&self, purpose: &str) -> PostgresRole {
        let name = format!("{}_{purpose}", self.name);
        let role = PostgresRole { name, password: Uuid::new_v4().simple().to_string() };
        self.run_on_server(&format!("CREATE ROLE {} LOGIN PASSWORD '{}'", role.name, role.password)).await;
        self.roles.lock().unwrap_or_else(PoisonError::into_inner).push(role.name.clone());
        role
    }

    pub async fn give_to(&self, role: &PostgresRole) {
        self.run_on_server(&format!("ALTER DATABASE {} OWNER TO {}", self.name, role.name)).await;
    }

    pub fn connection_string_of(&self, role: &PostgresRole) -> String {
        self.connection_string_with(&[("username", &role.name), ("password", &role.password)])
    }

    pub async fn connect_as(&self, role: &PostgresRole) -> Client {
        self.connect_with(&self.name, &role.name, Some(&role.password)).await
    }

    pub fn host_and_port(&self) -> (String, u16) {
        (self.setting("host", "localhost"), self.setting("port", "5432").parse().expect("the port is a number"))
    }

    pub async fn connect(&self) -> Client {
        self.connect_to(&self.name).await
    }

    pub async fn run_on_server(&self, sql: &str) {
        let client = self.connect_to(&self.setting("database", "postgres")).await;
        client.batch_execute(sql).await.unwrap_or_else(|error| panic!("{sql}: {error}"));
    }

    pub async fn wait_until_unused(&self) {
        let client = self.connect_to(&self.setting("database", "postgres")).await;
        let sql = "SELECT count(*) FROM pg_stat_activity WHERE datname = $1";
        loop {
            let row = client.query_one(sql, &[&self.name]).await.expect("the server lists its connections");
            if row.get::<_, i64>(0) == 0 {
                return;
            }

            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    pub async fn remove(self) {
        self.run_on_server(&format!("DROP DATABASE IF EXISTS {} WITH (FORCE)", self.name)).await;
        let roles = std::mem::take(&mut *self.roles.lock().unwrap_or_else(PoisonError::into_inner));
        for role in roles {
            self.run_on_server(&format!("DROP ROLE IF EXISTS {role}")).await;
        }
    }

    async fn connect_to(&self, database: &str) -> Client {
        let password = self.server.get("password").map(String::as_str);
        self.connect_with(database, &self.setting("username", "postgres"), password).await
    }

    async fn connect_with(&self, database: &str, user: &str, password: Option<&str>) -> Client {
        let (host, port) = self.host_and_port();
        let mut config = Config::new();
        config.host(host).port(port).dbname(database).user(user);
        if let Some(password) = password {
            config.password(password);
        }

        let (client, connection) = config.connect(NoTls).await.expect("the test server accepts connections");
        tokio::spawn(connection);
        client
    }

    fn setting(&self, name: &str, otherwise: &str) -> String {
        self.server.get(name).cloned().unwrap_or_else(|| otherwise.to_owned())
    }
}

fn settings_of(connection_string: &str) -> BTreeMap<String, String> {
    connection_string
        .split(';')
        .filter_map(|setting| setting.split_once('='))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect()
}
