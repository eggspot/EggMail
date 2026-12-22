use eggmail_auth::dmarc::DmarcPolicy;
use eggmail_storage::records::InboundDmarcAction;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Rejected,
    TryLater,
    NoUsableFrom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DmarcFindings {
    pub has_usable_from: bool,
    pub decisive: DmarcPolicy,
    pub is_unsettled: bool,
    pub is_overridden_by_arc: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DmarcDecision {
    pub refusal: Option<Refusal>,
    pub is_flagged: Vec<bool>,
}

pub fn decide(findings: DmarcFindings, actions: &[InboundDmarcAction]) -> DmarcDecision {
    let everyone_rejects = !actions.is_empty() && actions.iter().all(|action| *action == InboundDmarcAction::Reject);
    let refuse = |refusal| DmarcDecision { refusal: Some(refusal), is_flagged: vec![false; actions.len()] };
    let accept = |flags: bool| DmarcDecision {
        refusal: None,
        is_flagged: actions.iter().map(|action| flags && *action != InboundDmarcAction::RecordOnly).collect(),
    };
    if !findings.has_usable_from {
        return if everyone_rejects { refuse(Refusal::NoUsableFrom) } else { accept(true) };
    }

    let has_failed = findings.decisive != DmarcPolicy::None && !findings.is_overridden_by_arc;
    if everyone_rejects && findings.is_unsettled {
        return refuse(Refusal::TryLater);
    }
    if everyone_rejects && has_failed && findings.decisive == DmarcPolicy::Reject {
        return refuse(Refusal::Rejected);
    }

    accept(has_failed)
}
