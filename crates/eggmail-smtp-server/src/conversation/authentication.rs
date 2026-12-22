use eggmail_smtp_protocol::sasl::{decode_base64, encode_base64};
use eggmail_smtp_protocol::{PlainCredentials, Reply, replies};

use super::{Conversation, Halt};
use crate::connection::{End, unless_stopping};
use crate::metrics;
use crate::service::{SessionHandler, SmtpService};

const MAX_RESPONSE_LENGTH: usize = 4096;
const EMPTY_INITIAL_RESPONSE: &str = "=";
const CANCELLATION: &str = "*";
const CANCELLED: Reply = Reply::fixed(501, Some("5.0.0"), "Authentication cancelled");

impl<S: SmtpService> Conversation<'_, S> {
    pub(super) async fn authenticate(
        &mut self,
        mechanism: &str,
        initial_response: Option<String>,
    ) -> Result<(), End> {
        let first_response = initial_response.map(|response| match response.as_str() {
            EMPTY_INITIAL_RESPONSE => String::new(),
            _ => response,
        });
        let credentials = match mechanism {
            "PLAIN" => self.plain_credentials(first_response).await,
            "LOGIN" => self.login_credentials(first_response).await,
            _ => Err(Halt::Refused(replies::PARAMETER_NOT_IMPLEMENTED)),
        };
        match credentials {
            Ok(credentials) => self.check_credentials(credentials).await,
            Err(Halt::Refused(refusal)) => self.refuse(&refusal),
            Err(Halt::End(end)) => Err(end),
        }
    }

    async fn check_credentials(&mut self, credentials: PlainCredentials) -> Result<(), End> {
        let check = self.handler.authenticate(&self.session, credentials);
        match unless_stopping(&mut self.phase, check).await? {
            Ok(user) => {
                self.session.user = Some(user);
                self.state.authenticate();
                self.say(&replies::AUTH_OK);
                Ok(())
            }
            Err(refusal) => {
                metrics::AUTH_FAILURES.add(1);
                let delay = tokio::time::sleep(self.shared.options.auth_failure_delay);
                unless_stopping(&mut self.phase, delay).await?;
                self.refuse(&refusal)
            }
        }
    }

    async fn plain_credentials(&mut self, first_response: Option<String>) -> Result<PlainCredentials, Halt> {
        let response = match first_response {
            Some(response) => response,
            None => self.challenge("").await?,
        };
        decode_base64(&response).and_then(|response| PlainCredentials::parse(&response)).ok_or_else(syntax_error)
    }

    async fn login_credentials(&mut self, first_response: Option<String>) -> Result<PlainCredentials, Halt> {
        let user_name = match first_response {
            Some(user_name) => user_name,
            None => self.challenge("Username:").await?,
        };
        let password = self.challenge("Password:").await?;
        Ok(PlainCredentials {
            authorization_id: String::new(),
            user_name: decoded_text(&user_name)?,
            password: decoded_text(&password)?,
        })
    }

    async fn challenge(&mut self, prompt: &str) -> Result<String, Halt> {
        self.say(&Reply::new(334, None, encode_base64(prompt)));
        let line = self.connection.read_line(MAX_RESPONSE_LENGTH, self.shared.options.command_timeout).await?;
        match std::str::from_utf8(&line) {
            Ok(CANCELLATION) => Err(Halt::Refused(CANCELLED)),
            Ok(response) => Ok(response.to_owned()),
            Err(_) => Err(syntax_error()),
        }
    }
}

fn decoded_text(response: &str) -> Result<String, Halt> {
    decode_base64(response).and_then(|bytes| String::from_utf8(bytes).ok()).ok_or_else(syntax_error)
}

fn syntax_error() -> Halt {
    Halt::Refused(replies::ARGUMENT_SYNTAX_ERROR)
}
