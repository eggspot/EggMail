use crate::command::Verb;
use crate::replies;
use crate::reply::Reply;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionRules {
    pub offers_start_tls: bool,
    pub offers_auth: bool,
    pub allows_insecure_auth: bool,
    pub mail_requires_tls: bool,
    pub mail_requires_auth: bool,
    pub max_recipients: usize,
}

#[derive(Debug, Clone)]
pub struct SessionState {
    rules: SessionRules,
    greeting: Greeting,
    is_encrypted: bool,
    is_authenticated: bool,
    transaction: Option<Transaction>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Greeting {
    None,
    Helo,
    Ehlo,
}

#[derive(Debug, Clone, Copy)]
struct Transaction {
    recipient_count: usize,
    is_chunking: bool,
}

impl SessionState {
    pub fn new(rules: SessionRules, is_encrypted: bool) -> Self {
        Self { rules, greeting: Greeting::None, is_encrypted, is_authenticated: false, transaction: None }
    }

    pub fn rules(&self) -> &SessionRules {
        &self.rules
    }

    pub fn used_ehlo(&self) -> bool {
        self.greeting == Greeting::Ehlo
    }

    pub fn is_encrypted(&self) -> bool {
        self.is_encrypted
    }

    pub fn is_authenticated(&self) -> bool {
        self.is_authenticated
    }

    pub fn may_authenticate(&self) -> bool {
        self.rules.offers_auth && (self.is_encrypted || self.rules.allows_insecure_auth)
    }

    pub fn check(&self, verb: Verb) -> Result<(), Reply> {
        match verb {
            Verb::Noop | Verb::Quit | Verb::Help | Verb::Vrfy | Verb::Expn | Verb::Rset => Ok(()),
            Verb::Helo | Verb::Ehlo => {
                let is_chunking = self.transaction.is_some_and(|transaction| transaction.is_chunking);
                in_sequence(!is_chunking)
            }
            Verb::StartTls => self.check_start_tls(),
            Verb::Auth => self.check_auth(),
            Verb::Mail => self.check_mail(),
            Verb::Rcpt => {
                let transaction = self.transaction_before_data()?;
                refuse_if(transaction.recipient_count >= self.rules.max_recipients, replies::TOO_MANY_RECIPIENTS)
            }
            Verb::Data => {
                let transaction = self.transaction_before_data()?;
                refuse_if(transaction.recipient_count == 0, replies::NO_VALID_RECIPIENTS)
            }
            Verb::Bdat => {
                let transaction = self.transaction.ok_or(replies::BAD_SEQUENCE)?;
                refuse_if(transaction.recipient_count == 0, replies::NO_VALID_RECIPIENTS)
            }
        }
    }

    pub fn greet(&mut self, is_ehlo: bool) {
        self.greeting = if is_ehlo { Greeting::Ehlo } else { Greeting::Helo };
        self.end_transaction();
    }

    pub fn begin_transaction(&mut self) {
        self.transaction = Some(Transaction { recipient_count: 0, is_chunking: false });
    }

    pub fn add_recipient(&mut self) {
        if let Some(transaction) = &mut self.transaction {
            transaction.recipient_count += 1;
        }
    }

    pub fn begin_chunking(&mut self) {
        if let Some(transaction) = &mut self.transaction {
            transaction.is_chunking = true;
        }
    }

    pub fn end_transaction(&mut self) {
        self.transaction = None;
    }

    pub fn start_over_encrypted(&mut self) {
        *self = Self::new(self.rules, true);
    }

    pub fn authenticate(&mut self) {
        self.is_authenticated = true;
    }

    fn has_greeted(&self) -> bool {
        self.greeting != Greeting::None
    }

    fn transaction_before_data(&self) -> Result<Transaction, Reply> {
        self.transaction.filter(|transaction| !transaction.is_chunking).ok_or(replies::BAD_SEQUENCE)
    }

    fn check_start_tls(&self) -> Result<(), Reply> {
        refuse_if(!self.rules.offers_start_tls, replies::NOT_IMPLEMENTED)?;
        let is_fresh = !self.is_encrypted && !self.is_authenticated && self.transaction.is_none();
        in_sequence(self.has_greeted() && is_fresh)
    }

    fn check_auth(&self) -> Result<(), Reply> {
        refuse_if(!self.rules.offers_auth, replies::NOT_IMPLEMENTED)?;
        in_sequence(self.has_greeted() && !self.is_authenticated && self.transaction.is_none())?;
        refuse_if(!self.may_authenticate(), replies::AUTH_NEEDS_TLS)
    }

    fn check_mail(&self) -> Result<(), Reply> {
        in_sequence(self.has_greeted() && self.transaction.is_none())?;
        refuse_if(self.rules.mail_requires_tls && !self.is_encrypted, replies::TLS_REQUIRED)?;
        refuse_if(self.rules.mail_requires_auth && !self.is_authenticated, replies::AUTH_REQUIRED)
    }
}

fn in_sequence(is_in_sequence: bool) -> Result<(), Reply> {
    refuse_if(!is_in_sequence, replies::BAD_SEQUENCE)
}

fn refuse_if(is_refused: bool, reply: Reply) -> Result<(), Reply> {
    if is_refused { Err(reply) } else { Ok(()) }
}
