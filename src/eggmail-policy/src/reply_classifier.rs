mod rules;

use rules::{PERMANENT_RULES, Rule, TRANSIENT_RULES};

use crate::remote_reply::{RemoteReply, SmtpStage};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeliveryClass {
    Delivered,
    Transient,
    TransientThrottle,
    TransientGreylist,
    PermanentRecipient,
    PermanentSender,
    PermanentPolicy,
    PermanentContent,
    SoftBounceMailboxFull,
    PermanentConfigurationProblem,
}

impl DeliveryClass {
    pub fn is_permanent_failure(self) -> bool {
        matches!(
            self,
            Self::PermanentRecipient
                | Self::PermanentSender
                | Self::PermanentPolicy
                | Self::PermanentContent
                | Self::PermanentConfigurationProblem
        )
    }

    pub fn proves_recipient_is_gone(self) -> bool {
        self == Self::PermanentRecipient
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplyClassification {
    pub class: DeliveryClass,
    pub reason: &'static str,
}

pub fn classify(reply: &RemoteReply<'_>, stage: SmtpStage) -> ReplyClassification {
    let classified = |class, reason| ReplyClassification { class, reason };
    match reply.code / 100 {
        2 => classified(DeliveryClass::Delivered, "accepted (2xx)"),
        3 if reply.code == 354 && stage == SmtpStage::Data => {
            classified(DeliveryClass::Delivered, "start mail input (354)")
        }
        3 => classified(DeliveryClass::Transient, "unexpected intermediate reply (3xx)"),
        4 => first_match(TRANSIENT_RULES, reply, stage)
            .unwrap_or(classified(DeliveryClass::Transient, "temporary failure (4xx)")),
        5 => first_match(PERMANENT_RULES, reply, stage)
            .unwrap_or(classified(DeliveryClass::PermanentPolicy, "permanent failure (5xx)")),
        _ => classified(DeliveryClass::Transient, "unrecognized reply code; treated as temporary"),
    }
}

fn first_match(rules: &[Rule], reply: &RemoteReply<'_>, stage: SmtpStage) -> Option<ReplyClassification> {
    let severity = reply.code / 100;
    let status = reply.enhanced_status().filter(|status| status.class == severity);
    let lower_case_text = reply.text.to_ascii_lowercase();
    let rule = rules.iter().find(|rule| rule.matches(stage, reply.code, status, &lower_case_text))?;
    Some(ReplyClassification { class: rule.class, reason: rule.reason })
}
