use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use eggmail_auth::PublicSuffixList;
use eggmail_auth::arc::{
    ArcChainResult, ArcChainStatus, ArcFailure, ArcHeaderKind, ArcResults, ArcValidator, ArcValidatorOptions,
};
use eggmail_auth::authentication_results::{AuthenticationResults, MethodResult};
use eggmail_auth::dmarc::{
    DkimOutcome, DmarcEvaluation, DmarcEvaluator, DmarcInput, DmarcPolicy, DmarcStatus, SpfOutcome,
};
use eggmail_auth::spf::{SpfEvaluator, SpfIdentity, SpfOptions, SpfRequest, SpfResult, SpfStatus};
use eggmail_core::BoxFuture;
use eggmail_core::clock::Clock;
use eggmail_core::futures::join_all;
use eggmail_core::network_addresses::is_internal_network;
use eggmail_dkim::authentication_results::format_all;
use eggmail_dkim::{DkimResult, DkimStatus, DkimVerifier, VerifierOptions};
use eggmail_dns::DnsResolver;
use eggmail_mime::{HeaderList, header_names};
use eggmail_storage::records::{InboundAuthResults, InboundVerdict};
use tokio::time::timeout;

use super::dmarc_decision::DmarcFindings;
use super::header_analysis::HeaderAnalysis;
use super::metrics;
use super::options::InboundReceiveOptions;
use super::query_budget::QueryBudget;

pub const MAX_SPF_QUERIES: usize = 200;
pub const MAX_HELO_QUERIES: usize = 30;
pub const MAX_DKIM_QUERIES: usize = 20;
pub const MAX_ARC_QUERIES: usize = 40;
pub const MAX_DMARC_QUERIES: usize = 8;
const MAX_ARC_INSTANCES: usize = 10;
const MAX_DMARC_TIME: Duration = Duration::from_secs(5);
const MAX_SIGNATURES_READ: usize = 20;
const MAX_SIGNATURE_BYTES: usize = 16 * 1024;
const TIMED_OUT: &str = "verification timed out";

pub struct InboundVerifier {
    dns: Arc<dyn DnsResolver>,
    clock: Arc<dyn Clock>,
    options: Arc<InboundReceiveOptions>,
}

#[derive(Debug, Clone, Copy)]
pub struct InboundClient<'a> {
    pub address: IpAddr,
    pub helo: &'a str,
    pub mail_from: &'a str,
}

#[derive(Debug, Clone)]
pub struct InboundVerification {
    pub auth: InboundAuthResults,
    pub dmarc: DmarcFindings,
    pub shown_from_domain: Option<String>,
    pub has_timed_out: bool,
    pub header_field: String,
}

struct Checks {
    helo: Option<SpfResult>,
    mail_from: Option<Option<SpfResult>>,
    dkim: Option<Vec<DkimResult>>,
    arc: Option<ArcChainResult>,
}

struct Evaluated {
    evaluation: DmarcEvaluation,
    has_timed_out: bool,
    is_unsettled: bool,
}

struct DmarcOutcome {
    shown: Option<DmarcEvaluation>,
    verdict: InboundVerdict,
    decisive: DmarcPolicy,
    is_unsettled: bool,
    has_timed_out: bool,
    applied_policy: Option<DmarcPolicy>,
}

impl InboundVerifier {
    pub fn new(dns: Arc<dyn DnsResolver>, clock: Arc<dyn Clock>, options: Arc<InboundReceiveOptions>) -> Self {
        Self { dns, clock, options }
    }

    pub async fn verify(
        &self,
        client: InboundClient<'_>,
        message: &[u8],
        analysis: &HeaderAnalysis,
    ) -> InboundVerification {
        let started = self.clock.monotonic();
        let client = InboundClient { address: client.address.to_canonical(), helo: client.helo.trim(), ..client };
        let checks = self.run_checks(client, message).await;
        let has_stage_timed_out = checks.has_timed_out();
        let is_dkim_unfinished = checks.dkim.is_none();
        let helo = checks.helo.unwrap_or_else(|| timed_out_spf(client.helo));
        let mail_from = checks.mail_from.map(|result| {
            result.unwrap_or_else(|| timed_out_spf(domain_of(client.mail_from).unwrap_or_default()))
        });
        let spf = mail_from.as_ref().unwrap_or(&helo);
        let dkim = checks.dkim.unwrap_or_default();
        let signature_domains =
            if is_dkim_unfinished { signature_domains(&HeaderList::parse(message)) } else { Vec::new() };
        let evaluated = self.evaluate_dmarc(&analysis.from_domains, spf, &dkim, &signature_domains).await;
        let dmarc = conclude(evaluated, analysis);
        let is_overridden_by_arc = is_plain_failure(&dmarc, analysis)
            && checks.arc.as_ref().is_some_and(|chain| self.vouches(chain, message, &analysis.from_domains[0]));

        let (dkim_verdict, dkim_domain) = if is_dkim_unfinished {
            (InboundVerdict::TempError, None)
        } else {
            strongest_signature(&dkim)
        };
        let auth = InboundAuthResults {
            spf: spf_verdict(spf.status),
            spf_domain: Some(spf.domain.clone()).filter(|domain| !domain.is_empty()),
            spf_helo: spf_verdict(helo.status),
            dkim: dkim_verdict,
            dkim_domain,
            dmarc: dmarc.verdict,
            dmarc_policy: dmarc.applied_policy.map(|policy| policy.name().to_owned()),
            arc: checks.arc.as_ref().map_or(InboundVerdict::TempError, |chain| arc_verdict(chain.status)),
        };

        let mut results = Vec::new();
        if let Some(mail_from) = &mail_from {
            results.push(MethodResult::for_spf(mail_from.status, SpfIdentity::MailFrom, client.mail_from));
        }
        if !client.helo.is_empty() {
            results.push(MethodResult::for_spf(helo.status, SpfIdentity::Helo, client.helo));
        }
        if is_dkim_unfinished {
            results.extend(timed_out_method("dkim"));
        } else {
            results.extend(format_all(&dkim).iter().filter_map(|formatted| formatted.parse().ok()));
        }
        results.extend(dmarc.method_result());
        results.extend(match &checks.arc {
            Some(chain) => Some(chain.to_method_result(Some(client.address))),
            None => timed_out_method("arc"),
        });

        count_results(&auth);
        metrics::VERIFICATION_DURATION.record(self.clock.elapsed_since(started).as_secs_f64());
        InboundVerification {
            auth,
            dmarc: DmarcFindings {
                has_usable_from: analysis.has_usable_from(),
                decisive: dmarc.decisive,
                is_unsettled: dmarc.is_unsettled && dmarc.decisive != DmarcPolicy::Reject,
                is_overridden_by_arc,
            },
            shown_from_domain: dmarc.shown.map(|evaluation| evaluation.from_domain),
            has_timed_out: has_stage_timed_out || dmarc.has_timed_out,
            header_field: self.header_field(results),
        }
    }

    async fn run_checks(&self, client: InboundClient<'_>, message: &[u8]) -> Checks {
        let checks_spf = self.options.checks_spf_for_internal_clients || !is_internal_network(client.address);
        let limit = self.options.verification_timeout;
        let helo = async {
            if !checks_spf {
                return Some(unchecked_spf(client.helo));
            }

            let options = SpfOptions { max_lookups: 4, max_void_lookups: 1, max_mx_and_ptr_names: 3, ..self.spf_options() };
            let request = SpfRequest::for_helo(client.address, client.helo);
            timeout(limit, self.spf_evaluator(MAX_HELO_QUERIES, options).check(&request)).await.ok()
        };
        let mail_from = async {
            if client.mail_from.is_empty() {
                return None;
            }
            if !checks_spf {
                return Some(Some(unchecked_spf(domain_of(client.mail_from).unwrap_or_default())));
            }

            let request = SpfRequest::for_mail_from(client.address, client.helo, client.mail_from);
            let evaluator = self.spf_evaluator(MAX_SPF_QUERIES, self.spf_options());
            Some(timeout(limit, evaluator.check(&request)).await.ok())
        };
        let dkim = async {
            let dns = self.limited_dns(MAX_DKIM_QUERIES);
            let verifier = DkimVerifier::new(dns, Arc::clone(&self.clock), VerifierOptions::default());
            timeout(limit, verifier.verify(message)).await.ok()
        };
        let arc = async {
            let options = ArcValidatorOptions { max_instances: MAX_ARC_INSTANCES, ..ArcValidatorOptions::default() };
            let validator = ArcValidator::new(self.limited_dns(MAX_ARC_QUERIES), options);
            timeout(limit, validator.validate(message)).await.ok().map(with_plain_length_reason)
        };
        let (helo, mail_from, dkim, arc) = tokio::join!(helo, mail_from, dkim, arc);
        Checks { helo, mail_from, dkim, arc }
    }

    async fn evaluate_dmarc(
        &self,
        from_domains: &[String],
        spf: &SpfResult,
        dkim: &[DkimResult],
        unverified_signers: &[String],
    ) -> Vec<Evaluated> {
        let limit = self.options.verification_timeout.min(MAX_DMARC_TIME);
        let signed: Vec<DkimOutcome> = dkim.iter().filter_map(dkim_outcome).collect();
        let evaluate = |from_domain: &String| -> BoxFuture<'_, Evaluated> {
            let input = DmarcInput {
                from_domain: from_domain.clone(),
                spf: SpfOutcome { status: spf.status, domain: Some(spf.domain.clone()) },
                dkim: signed.clone(),
            };
            let could_still_pass = could_pass_after_retry(from_domain, spf, dkim, unverified_signers);
            Box::pin(async move {
                let evaluator = DmarcEvaluator::new(self.limited_dns(MAX_DMARC_QUERIES));
                let finished = timeout(limit, evaluator.evaluate(&input)).await.ok();
                let has_timed_out = finished.is_none();
                let evaluation = finished.unwrap_or_else(|| {
                    DmarcEvaluation::without_policy(DmarcStatus::TempError, &input.from_domain, TIMED_OUT)
                });
                let is_unsettled = evaluation.status == DmarcStatus::TempError
                    || (evaluation.status == DmarcStatus::Fail && could_still_pass);
                Evaluated { evaluation, has_timed_out, is_unsettled }
            })
        };
        join_all(from_domains.iter().map(evaluate)).await
    }

    fn vouches(&self, chain: &ArcChainResult, message: &[u8], from_domain: &str) -> bool {
        if chain.status != ArcChainStatus::Pass || chain.instance_count != chain.seal_domains.len() {
            return false;
        }

        let is_trusted = |sealer: &String| self.options.trusted_sealers.iter().any(|name| name.eq_ignore_ascii_case(sealer));
        chain.seal_domains.last().is_some_and(is_trusted)
            && HeaderList::parse(message)
                .iter()
                .filter(|header| header.name_is(ArcHeaderKind::AuthenticationResults.name()))
                .filter_map(|header| ArcResults::parse_value(&header.value()).ok())
                .filter(|sealed| sealed.instance == chain.instance_count)
                .filter_map(|sealed| sealed.results)
                .any(|results| has_aligned_pass(&results, from_domain))
    }

    fn header_field(&self, results: Vec<MethodResult>) -> String {
        let field = AuthenticationResults {
            results,
            ..AuthenticationResults::new(&self.options.authentication_results_id)
        };
        format!("{}: {}\r\n", header_names::AUTHENTICATION_RESULTS, field.to_field_body())
    }

    fn spf_options(&self) -> SpfOptions {
        SpfOptions {
            receiving_host: self.options.host_name.clone(),
            evaluates_explanations: false,
            ..SpfOptions::default()
        }
    }

    fn spf_evaluator(&self, max_queries: usize, options: SpfOptions) -> SpfEvaluator {
        SpfEvaluator::new(self.limited_dns(max_queries), Arc::clone(&self.clock), options)
    }

    fn limited_dns(&self, max_queries: usize) -> Arc<dyn DnsResolver> {
        Arc::new(QueryBudget::new(Arc::clone(&self.dns), max_queries))
    }
}

impl Checks {
    fn has_timed_out(&self) -> bool {
        self.helo.is_none() || matches!(self.mail_from, Some(None)) || self.dkim.is_none() || self.arc.is_none()
    }
}

impl DmarcOutcome {
    fn method_result(&self) -> Option<MethodResult> {
        let result = |reason: &str| {
            MethodResult::new("dmarc", self.verdict.name()).ok().map(|result| result.with_reason(reason))
        };
        match &self.shown {
            None => result("no usable From header"),
            Some(evaluation) if self.verdict == InboundVerdict::TempError => {
                result("could not be settled")?.with_property("header", "from", &evaluation.from_domain).ok()
            }
            Some(evaluation) => Some(MethodResult::for_dmarc(evaluation)),
        }
    }
}

fn conclude(evaluated: Vec<Evaluated>, analysis: &HeaderAnalysis) -> DmarcOutcome {
    let is_unsettled = evaluated.iter().any(|one| one.is_unsettled);
    let has_timed_out = evaluated.iter().any(|one| one.has_timed_out);
    let settled_failure = |one: &&Evaluated| !one.is_unsettled && one.evaluation.status == DmarcStatus::Fail;
    let decisive = evaluated
        .iter()
        .filter(settled_failure)
        .map(|one| one.evaluation.disposition)
        .max()
        .unwrap_or(DmarcPolicy::None);
    let deciding = evaluated
        .iter()
        .filter(settled_failure)
        .find(|one| decisive != DmarcPolicy::None && one.evaluation.disposition == decisive);
    let strictest = evaluated.iter().rev().max_by_key(|one| strictness(&one.evaluation));
    let (Some(strictest), true) = (strictest, analysis.has_usable_from()) else {
        return DmarcOutcome {
            shown: None,
            verdict: InboundVerdict::PermError,
            decisive,
            is_unsettled,
            has_timed_out,
            applied_policy: None,
        };
    };

    let verdict = if decisive != DmarcPolicy::None {
        InboundVerdict::Fail
    } else if is_unsettled {
        InboundVerdict::TempError
    } else {
        dmarc_verdict(strictest.evaluation.status)
    };
    DmarcOutcome {
        shown: Some(deciding.unwrap_or(strictest).evaluation.clone()),
        verdict,
        decisive,
        is_unsettled,
        has_timed_out,
        applied_policy: strictest.evaluation.applied_policy,
    }
}

fn is_plain_failure(dmarc: &DmarcOutcome, analysis: &HeaderAnalysis) -> bool {
    analysis.has_usable_from()
        && analysis.from_domains.len() == 1
        && !dmarc.is_unsettled
        && dmarc.shown.as_ref().is_some_and(|evaluation| evaluation.status == DmarcStatus::Fail)
}

fn strictness(evaluation: &DmarcEvaluation) -> u8 {
    match evaluation.status {
        DmarcStatus::Fail => match evaluation.disposition {
            DmarcPolicy::None => 10,
            DmarcPolicy::Quarantine => 11,
            DmarcPolicy::Reject => 12,
        },
        DmarcStatus::TempError => 8,
        DmarcStatus::PermError => 7,
        DmarcStatus::None => 6,
        DmarcStatus::Pass => 0,
    }
}

fn could_pass_after_retry(
    from_domain: &str,
    spf: &SpfResult,
    dkim: &[DkimResult],
    unverified_signers: &[String],
) -> bool {
    let is_undecided = |result: &DkimResult| {
        result.status == DkimStatus::TempError
            && result.domain.as_deref().is_none_or(|domain| is_aligned(domain, from_domain))
    };
    (spf.status == SpfStatus::TempError && is_aligned(&spf.domain, from_domain))
        || dkim.iter().any(is_undecided)
        || unverified_signers.iter().any(|signer| is_aligned(signer, from_domain))
}

fn has_aligned_pass(results: &AuthenticationResults, from_domain: &str) -> bool {
    let has_pass = |method: &str, category: &str, property: &str| {
        results.for_method(method).filter(|result| result.result == "pass").any(|result| {
            let checked = result.property(category, property).unwrap_or_default();
            is_aligned(checked.rsplit('@').next().unwrap_or_default(), from_domain)
        })
    };
    has_pass("dmarc", "header", "from") || has_pass("spf", "smtp", "mailfrom") || has_pass("dkim", "header", "d")
}

fn is_aligned(domain: &str, from_domain: &str) -> bool {
    let domain = domain.trim().trim_end_matches('.').to_lowercase();
    !domain.is_empty() && PublicSuffixList::bundled().have_same_organizational_domain(&domain, from_domain)
}

fn signature_domains(headers: &HeaderList<'_>) -> Vec<String> {
    headers
        .iter()
        .filter(|header| !header.is_malformed() && header.name_is(header_names::DKIM_SIGNATURE))
        .take(MAX_SIGNATURES_READ)
        .filter_map(|header| domain_tag(&header.value_up_to(MAX_SIGNATURE_BYTES)))
        .collect()
}

fn domain_tag(signature: &str) -> Option<String> {
    signature.split(';').find_map(|tag| {
        let (name, value) = tag.split_once('=')?;
        let domain = value.split_whitespace().next()?;
        name.trim().eq_ignore_ascii_case("d").then(|| domain.to_owned())
    })
}

fn strongest_signature(results: &[DkimResult]) -> (InboundVerdict, Option<String>) {
    let strength = |result: &&DkimResult| match result.status {
        DkimStatus::Pass => 10,
        DkimStatus::Fail => 5,
        DkimStatus::PermError => 4,
        DkimStatus::TempError => 3,
        DkimStatus::Neutral => 2,
        DkimStatus::None => 0,
    };
    let strongest = results.iter().rev().max_by_key(strength);
    strongest.map_or((InboundVerdict::None, None), |result| (dkim_verdict(result.status), result.domain.clone()))
}

fn dkim_outcome(result: &DkimResult) -> Option<DkimOutcome> {
    let domain = result.domain.clone()?;
    Some(DkimOutcome { domain, selector: result.selector.clone(), has_passed: result.status == DkimStatus::Pass })
}

fn with_plain_length_reason(chain: ArcChainResult) -> ArcChainResult {
    match chain.failure {
        Some(ArcFailure::TooManyInstances) => ArcChainResult::failed(ArcFailure::TooManyInstances, "too_long"),
        _ => chain,
    }
}

fn timed_out_method(method: &str) -> Option<MethodResult> {
    MethodResult::new(method, "temperror").ok().map(|result| result.with_reason(TIMED_OUT))
}

fn timed_out_spf(domain: &str) -> SpfResult {
    spf_without_check(SpfStatus::TempError, domain, TIMED_OUT)
}

fn unchecked_spf(domain: &str) -> SpfResult {
    spf_without_check(SpfStatus::None, domain, "client address is internal; SPF not checked")
}

fn spf_without_check(status: SpfStatus, domain: &str, reason: &str) -> SpfResult {
    SpfResult { status, domain: domain.to_lowercase(), reason: Some(reason.to_owned()), ..SpfResult::default() }
}

fn domain_of(mailbox: &str) -> Option<&str> {
    mailbox.rsplit_once('@').map(|(_, domain)| domain)
}

fn spf_verdict(status: SpfStatus) -> InboundVerdict {
    match status {
        SpfStatus::None => InboundVerdict::None,
        SpfStatus::Neutral => InboundVerdict::Neutral,
        SpfStatus::Pass => InboundVerdict::Pass,
        SpfStatus::Fail => InboundVerdict::Fail,
        SpfStatus::SoftFail => InboundVerdict::SoftFail,
        SpfStatus::TempError => InboundVerdict::TempError,
        SpfStatus::PermError => InboundVerdict::PermError,
    }
}

fn dkim_verdict(status: DkimStatus) -> InboundVerdict {
    match status {
        DkimStatus::None => InboundVerdict::None,
        DkimStatus::Pass => InboundVerdict::Pass,
        DkimStatus::Fail => InboundVerdict::Fail,
        DkimStatus::Neutral => InboundVerdict::Neutral,
        DkimStatus::TempError => InboundVerdict::TempError,
        DkimStatus::PermError => InboundVerdict::PermError,
    }
}

fn dmarc_verdict(status: DmarcStatus) -> InboundVerdict {
    match status {
        DmarcStatus::None => InboundVerdict::None,
        DmarcStatus::Pass => InboundVerdict::Pass,
        DmarcStatus::Fail => InboundVerdict::Fail,
        DmarcStatus::TempError => InboundVerdict::TempError,
        DmarcStatus::PermError => InboundVerdict::PermError,
    }
}

fn arc_verdict(status: ArcChainStatus) -> InboundVerdict {
    match status {
        ArcChainStatus::None => InboundVerdict::None,
        ArcChainStatus::Pass => InboundVerdict::Pass,
        ArcChainStatus::Fail => InboundVerdict::Fail,
    }
}

fn count_results(auth: &InboundAuthResults) {
    let results = [
        ("spf", auth.spf),
        ("spf_helo", auth.spf_helo),
        ("dkim", auth.dkim),
        ("dmarc", auth.dmarc),
        ("arc", auth.arc),
    ];
    for (mechanism, verdict) in results {
        metrics::AUTHENTICATION.add_for(&[mechanism, verdict.name()], 1);
    }
}
