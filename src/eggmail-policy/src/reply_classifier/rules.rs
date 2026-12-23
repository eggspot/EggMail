use super::DeliveryClass::{
    self, PermanentConfigurationProblem, PermanentContent, PermanentPolicy, PermanentRecipient, PermanentSender,
    SoftBounceMailboxFull, Transient, TransientGreylist, TransientThrottle,
};
use crate::remote_reply::{EnhancedStatus, SmtpStage};

const GREYLIST_WORDS: &[&str] = &["greylist", "graylist", "grey-list", "gray-list", "grey list", "gray list"];

const THROTTLE_WORDS: &[&str] = &[
    "rate limit",
    "rate-limit",
    "ratelimit",
    "rate limited",
    "at a rate",
    "rate of",
    "throttl",
    "too many connections",
    "too many messages",
    "too many emails",
    "too many mails",
    "too many concurrent",
    "too many sessions",
    "too many errors",
    "too frequent",
    "slow down",
    "unusually high",
    "temporarily deferred",
    "temporarily rate",
    "connection limit",
    "concurrent connection",
    "concurrent session",
    "sending quota",
    "sending limit",
    "sending rate",
    "message rate",
    "exceeded the maximum number of connections",
    "thread limit",
    "server busy",
    "try again slower",
];

const MAILBOX_FULL_WORDS: &[&str] = &[
    "mailbox full",
    "mailbox is full",
    "mailbox size limit",
    "mailbox over quota",
    "mailbox has exceeded",
    "over quota",
    "over the quota",
    "over its quota",
    "quota exceeded",
    "exceeded storage allocation",
    "exceeded its quota",
    "exceeds quota",
    "insufficient storage",
    "out of storage",
    "storage allocation",
    "disk quota",
    "user is over",
    "inbox is full",
    "mailbox quota",
];

const TOO_MANY_RECIPIENTS_WORDS: &[&str] = &["too many recipients", "recipient limit", "too many rcpt"];

const TOO_LARGE_WORDS: &[&str] = &[
    "message too large",
    "message size exceeds",
    "message is too large",
    "size limit",
    "exceeds the maximum message size",
    "exceeds maximum message size",
    "message length exceeds",
    "too big",
    "maximum message size",
    "mail size exceeds",
    "message exceeds",
    "size exceeds",
    "exceeds the size",
];

const SENDER_WORDS: &[&str] = &[
    "sender verify",
    "sender verification",
    "sender address rejected",
    "sender rejected",
    "domain of sender",
    "sender domain",
    "sender's domain",
    "bad sender",
    "invalid sender",
    "sender address",
    "null sender",
];

const SENDER_AUTH_WORDS: &[&str] = &[
    "spf",
    "dkim",
    "dmarc",
    "not authenticated",
    "unauthenticated",
    "authentication checks",
    "sender authentication",
    "sender policy framework",
    "authentication-results",
    "not pass authentication",
    "does not pass",
    "fails authentication",
];

const RELAY_AUTH_WORDS: &[&str] = &[
    "authentication required",
    "auth required",
    "must authenticate",
    "smtp auth",
    "authentication failed",
    "invalid credentials",
    "authentication credentials",
    "authentication unsuccessful",
    "username and password not accepted",
];

const RECIPIENT_WORDS: &[&str] = &[
    "user unknown",
    "unknown user",
    "no such user",
    "no such recipient",
    "no such address",
    "no such mailbox",
    "recipient not found",
    "recipient unknown",
    "unknown recipient",
    "recipient address rejected: user",
    "does not exist",
    "doesn't exist",
    "doesnt exist",
    "invalid recipient",
    "invalid mailbox",
    "invalid address",
    "mailbox unavailable",
    "mailbox not found",
    "mailbox disabled",
    "account disabled",
    "account has been disabled",
    "account is disabled",
    "unrouteable address",
    "unroutable address",
    "bad destination",
    "no mailbox",
    "user not found",
    "unknown mailbox",
    "doesn't have a yahoo.com account",
    "not a valid mailbox",
    "address not found",
    "deactivated",
    "domain does not accept mail",
    "does not accept mail",
    "no such person",
    "not our customer",
    "undeliverable address",
];

const BLOCKLIST_WORDS: &[&str] = &[
    "spamhaus",
    "dnsbl",
    "blacklist",
    "blocklist",
    "block list",
    "black list",
    "barracuda",
    "sorbs",
    "spamcop",
    "listed at",
    "listed in",
    "reputation",
    "rbl",
    "banned",
    "ip address is blocked",
    "blocked using",
    "abuseat",
    "cbl.",
    "uceprotect",
    "invaluement",
];

const CONTENT_WORDS: &[&str] = &[
    "spam",
    "unsolicited",
    "virus",
    "malware",
    "phishing",
    "suspicious",
    "infected",
    "content",
    "bulk mail",
    "message looks",
    "attachment",
    "executable",
    "prohibited url",
    "malicious",
    "dangerous",
    "message rejected as",
    "header",
    "rfc 5322",
    "rfc5322",
    "rfc 822",
    "does not comply",
];

const POLICY_WORDS: &[&str] = &[
    "blocked",
    "denied",
    "rcpthosts",
    "not allowed",
    "not permitted",
    "refused",
    "relay",
    "relaying",
    "prohibit",
    "policy",
    "forbidden",
    "ptr",
    "reverse dns",
    "rdns",
    "not accepted",
    "administrative",
    "rejected due to",
    "tls required",
    "encryption required",
];

pub(super) static TRANSIENT_RULES: &[Rule] = &[
    words(GREYLIST_WORDS, TransientGreylist, "greylisting"),
    words(THROTTLE_WORDS, TransientThrottle, "rate limiting / throttling text"),
    words(MAILBOX_FULL_WORDS, SoftBounceMailboxFull, "mailbox full / over quota").except_at(SmtpStage::MailFrom),
    words(TOO_MANY_RECIPIENTS_WORDS, Transient, "too many recipients in one transaction"),
    enhanced(2, 2, SoftBounceMailboxFull, "4.2.2 mailbox full"),
    enhanced(5, 3, Transient, "4.5.3 too many recipients"),
    enhanced(4, 5, TransientThrottle, "4.4.5 mail system congestion"),
    subject(7, Transient, "4.7.x during handshake (temporary auth/TLS problem)").at(&[SmtpStage::Handshake]),
    subject(7, TransientThrottle, "4.7.x temporary policy deferral / throttling"),
    subject(1, Transient, "4.1.x temporary address problem"),
    subject(2, Transient, "4.2.x temporary mailbox problem"),
    subject(3, Transient, "4.3.x temporary mail system problem"),
    subject(4, Transient, "4.4.x temporary network or routing problem"),
    subject(5, Transient, "4.5.x temporary protocol problem"),
    subject(6, Transient, "4.6.x temporary content problem"),
    subject(0, Transient, "4.0.x temporary failure"),
    code(421, Transient, "421 service not available / closing channel"),
    code(450, Transient, "450 mailbox temporarily unavailable"),
    code(451, Transient, "451 local error in processing"),
    code(452, Transient, "452 insufficient system storage or too many recipients"),
    code(454, Transient, "454 TLS or authentication temporarily unavailable"),
];

pub(super) static PERMANENT_RULES: &[Rule] = &[
    enhanced(1, 1, PermanentRecipient, "5.1.1 bad destination mailbox address"),
    enhanced(1, 2, PermanentRecipient, "5.1.2 bad destination system address (domain)"),
    enhanced(1, 3, PermanentRecipient, "5.1.3 bad destination mailbox address syntax"),
    enhanced(1, 4, PermanentRecipient, "5.1.4 destination mailbox address ambiguous"),
    enhanced(1, 6, PermanentRecipient, "5.1.6 mailbox has moved"),
    enhanced(1, 7, PermanentSender, "5.1.7 bad sender mailbox address syntax"),
    enhanced(1, 8, PermanentSender, "5.1.8 bad sender system address"),
    enhanced(1, 10, PermanentRecipient, "5.1.10 recipient not found / domain accepts no mail"),
    enhanced(2, 1, PermanentRecipient, "5.2.1 mailbox disabled / not accepting messages"),
    enhanced(2, 2, SoftBounceMailboxFull, "5.2.2 mailbox full"),
    enhanced(2, 3, PermanentConfigurationProblem, "5.2.3 message length exceeds administrative limit"),
    enhanced(2, 4, PermanentRecipient, "5.2.4 mailing list expansion problem"),
    details(
        3,
        1,
        u16::MAX,
        PermanentConfigurationProblem,
        "5.3.x mail system problem (size, capability, configuration)",
    ),
    enhanced(4, 1, PermanentRecipient, "5.4.1 recipient address rejected by directory").at(&[SmtpStage::RcptTo]),
    enhanced(4, 5, PermanentPolicy, "5.4.5 sending quota exceeded"),
    details(4, 1, u16::MAX, PermanentConfigurationProblem, "5.4.x routing or network problem"),
    details(5, 1, u16::MAX, PermanentConfigurationProblem, "5.5.x SMTP protocol problem"),
    details(6, 1, u16::MAX, PermanentContent, "5.6.x message content or media problem"),
    enhanced(7, 8, PermanentConfigurationProblem, "5.7.8 authentication credentials invalid"),
    enhanced(7, 10, PermanentPolicy, "5.7.10 encryption required"),
    details(7, 20, 24, PermanentSender, "5.7.20-24 sender authentication (SPF/DKIM) failed"),
    enhanced(7, 25, PermanentPolicy, "5.7.25 reverse DNS (PTR) required"),
    enhanced(7, 26, PermanentSender, "5.7.26 sender not authenticated (SPF/DKIM/DMARC)"),
    enhanced(7, 27, PermanentSender, "5.7.27 sender address has null MX"),
    enhanced(7, 30, PermanentPolicy, "5.7.30 TLS required"),
    details(7, 500, 505, PermanentPolicy, "5.7.50x Microsoft policy rejection"),
    enhanced(7, 509, PermanentSender, "5.7.509 sending domain fails DMARC"),
    enhanced(7, 510, PermanentPolicy, "5.7.510 recipient does not accept mail from this sender"),
    enhanced(7, 511, PermanentPolicy, "5.7.511 sender banned"),
    enhanced(7, 512, PermanentContent, "5.7.512 message not RFC 5322 compliant"),
    details(7, 600, 799, PermanentPolicy, "5.7.6xx/7xx Microsoft IP or domain block"),
    words(SENDER_WORDS, PermanentSender, "sender address or domain rejected"),
    words(SENDER_AUTH_WORDS, PermanentSender, "sender authentication (SPF/DKIM/DMARC) failure"),
    words(RELAY_AUTH_WORDS, PermanentConfigurationProblem, "authentication required or failed for this route"),
    words(THROTTLE_WORDS, PermanentPolicy, "permanent rate or sending limit rejection"),
    words(MAILBOX_FULL_WORDS, SoftBounceMailboxFull, "mailbox full / over quota").except_at(SmtpStage::MailFrom),
    words(TOO_LARGE_WORDS, PermanentConfigurationProblem, "message too large"),
    words(RECIPIENT_WORDS, PermanentRecipient, "recipient unknown or mailbox disabled").except_at(SmtpStage::MailFrom),
    words(BLOCKLIST_WORDS, PermanentPolicy, "blocklisted or poor reputation"),
    words(CONTENT_WORDS, PermanentContent, "content rejected (spam, virus, malformed)").at(&[
        SmtpStage::RcptTo,
        SmtpStage::Data,
        SmtpStage::EndOfData,
    ]),
    words(POLICY_WORDS, PermanentPolicy, "rejected by policy"),
    subject(7, PermanentPolicy, "5.7.x security or policy rejection"),
    subject(3, PermanentConfigurationProblem, "5.3.0 mail system problem"),
    subject(4, PermanentConfigurationProblem, "5.4.0 routing problem"),
    subject(5, PermanentConfigurationProblem, "5.5.0 protocol problem"),
    subject(6, PermanentContent, "5.6.0 content problem"),
    code(521, PermanentRecipient, "521 host does not accept mail"),
    code(556, PermanentRecipient, "556 domain does not accept mail"),
    code(552, SoftBounceMailboxFull, "552 exceeded storage allocation").at(&[SmtpStage::RcptTo]),
    code(552, PermanentConfigurationProblem, "552 message size exceeded"),
    code(500, PermanentConfigurationProblem, "500 syntax error"),
    code(501, PermanentConfigurationProblem, "501 syntax error in parameters"),
    code(502, PermanentConfigurationProblem, "502 command not implemented"),
    code(503, PermanentConfigurationProblem, "503 bad sequence of commands"),
    code(504, PermanentConfigurationProblem, "504 parameter not implemented"),
    code(530, PermanentConfigurationProblem, "530 authentication or STARTTLS required"),
    code(534, PermanentConfigurationProblem, "534 authentication mechanism too weak"),
    code(535, PermanentConfigurationProblem, "535 authentication credentials rejected"),
    anything(PermanentConfigurationProblem, "permanent failure during EHLO/STARTTLS/AUTH").at(&[SmtpStage::Handshake]),
    anything(PermanentPolicy, "connection or greeting refused").at(&[SmtpStage::Connect]),
    anything(PermanentSender, "sender refused").at(&[SmtpStage::MailFrom]),
    code(550, PermanentRecipient, "550 mailbox unavailable").at(&[SmtpStage::RcptTo]),
    code(551, PermanentRecipient, "551 user not local").at(&[SmtpStage::RcptTo]),
    code(553, PermanentRecipient, "553 mailbox name not allowed").at(&[SmtpStage::RcptTo]),
    anything(PermanentPolicy, "recipient refused by policy").at(&[SmtpStage::RcptTo]),
    anything(PermanentContent, "message refused at DATA").at(&[SmtpStage::Data]),
    anything(PermanentContent, "message refused after content").at(&[SmtpStage::EndOfData]),
];

pub(super) struct Rule {
    evidence: Evidence,
    stages: u8,
    pub(super) class: DeliveryClass,
    pub(super) reason: &'static str,
}

enum Evidence {
    Anything,
    Code(u16),
    Enhanced { subject: u16, first_detail: u16, last_detail: u16 },
    Words(&'static [&'static str]),
}

const EVERY_STAGE: u8 = u8::MAX;

const fn stage_bit(stage: SmtpStage) -> u8 {
    1 << stage as u8
}

const fn rule(evidence: Evidence, class: DeliveryClass, reason: &'static str) -> Rule {
    Rule { evidence, stages: EVERY_STAGE, class, reason }
}

const fn anything(class: DeliveryClass, reason: &'static str) -> Rule {
    rule(Evidence::Anything, class, reason)
}

const fn code(code: u16, class: DeliveryClass, reason: &'static str) -> Rule {
    rule(Evidence::Code(code), class, reason)
}

const fn words(words: &'static [&'static str], class: DeliveryClass, reason: &'static str) -> Rule {
    rule(Evidence::Words(words), class, reason)
}

const fn enhanced(subject: u16, detail: u16, class: DeliveryClass, reason: &'static str) -> Rule {
    details(subject, detail, detail, class, reason)
}

const fn subject(subject: u16, class: DeliveryClass, reason: &'static str) -> Rule {
    details(subject, 0, u16::MAX, class, reason)
}

const fn details(
    subject: u16,
    first_detail: u16,
    last_detail: u16,
    class: DeliveryClass,
    reason: &'static str,
) -> Rule {
    rule(Evidence::Enhanced { subject, first_detail, last_detail }, class, reason)
}

impl Rule {
    const fn at(mut self, stages: &[SmtpStage]) -> Self {
        self.stages = 0;
        let mut index = 0;
        while index < stages.len() {
            self.stages |= stage_bit(stages[index]);
            index += 1;
        }
        self
    }

    const fn except_at(mut self, stage: SmtpStage) -> Self {
        self.stages = EVERY_STAGE & !stage_bit(stage);
        self
    }

    pub(super) fn matches(
        &self,
        stage: SmtpStage,
        code: u16,
        status: Option<EnhancedStatus>,
        lower_case_text: &str,
    ) -> bool {
        self.stages & stage_bit(stage) != 0
            && match self.evidence {
                Evidence::Anything => true,
                Evidence::Code(expected) => code == expected,
                Evidence::Enhanced { subject, first_detail, last_detail } => status.is_some_and(|status| {
                    status.subject == subject && (first_detail..=last_detail).contains(&status.detail)
                }),
                Evidence::Words(words) => words.iter().any(|word| lower_case_text.contains(word)),
            }
    }
}
