#[cfg(test)]
mod tests;

use eggmail_storage::records::{InboundAuthResults, InboundVerdict};
use eggmail_storage::rules::inbound_routing::ascii_domain;

pub fn vouches_for_sender(auth: &InboundAuthResults, sender: &str) -> bool {
    let Some(domain) = domain_of(sender) else {
        return false;
    };
    let is_sender_domain = |vouched: Option<&String>| vouched.is_some_and(|vouched| ascii_domain(vouched) == domain);
    (auth.spf == InboundVerdict::Pass && is_sender_domain(auth.spf_domain.as_ref())) || signs_for(auth, &domain)
}

fn signs_for(auth: &InboundAuthResults, domain: &str) -> bool {
    let covers = |signer: &String| {
        let signer = ascii_domain(signer);
        let parent = domain.strip_suffix(signer.as_str());
        signer.contains('.') && parent.is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    };
    auth.dkim == InboundVerdict::Pass && auth.dkim_domain.as_ref().is_some_and(covers)
}

fn domain_of(address: &str) -> Option<String> {
    address.rsplit_once('@').map(|(_, domain)| ascii_domain(domain)).filter(|domain| !domain.is_empty())
}
