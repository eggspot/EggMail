use std::net::IpAddr;
use std::sync::Arc;

use eggmail_core::{BoxFuture, Clock};
use eggmail_dns::names::reverse_lookup_name;
use eggmail_dns::{DnsResolver, DnsResponse, MxRecord, RecordData, RecordType};

use crate::spf::domain_names::{normalize_checked, normalize_expanded};
use crate::spf::macros::{MacroContext, MacroKind, MacroString};
use crate::spf::options::SpfOptions;
use crate::spf::record::{Directive, Mechanism, PrefixLengths, SpfRecord, is_in_network, is_spf_record};
use crate::spf::result::{SpfRequest, SpfResult, SpfSessionResult, SpfStatus};

pub struct SpfEvaluator {
    dns: Arc<dyn DnsResolver>,
    clock: Arc<dyn Clock>,
    options: SpfOptions,
}

struct Evaluation<'a> {
    dns: &'a dyn DnsResolver,
    options: &'a SpfOptions,
    request: &'a SpfRequest,
    client_ip: IpAddr,
    unix_time: i64,
    lookup_count: usize,
    void_lookup_count: usize,
    validated_names: Option<Vec<String>>,
}

#[derive(Default)]
struct Verdict {
    status: SpfStatus,
    matched_mechanism: Option<String>,
    explanation: Option<String>,
    reason: Option<String>,
}

enum EvaluationError {
    Temporary(String),
    Permanent(String),
}

impl SpfEvaluator {
    pub fn new(dns: Arc<dyn DnsResolver>, clock: Arc<dyn Clock>, options: SpfOptions) -> Self {
        Self { dns, clock, options }
    }

    pub async fn check(&self, request: &SpfRequest) -> SpfResult {
        let Some(domain) = normalize_checked(&request.domain) else {
            return SpfResult {
                domain: request.domain.to_ascii_lowercase(),
                reason: Some("not a valid domain name".to_owned()),
                ..SpfResult::default()
            };
        };
        let mut evaluation = Evaluation {
            dns: self.dns.as_ref(),
            options: &self.options,
            request,
            client_ip: request.client_ip.to_canonical(),
            unix_time: self.clock.now().unix_timestamp(),
            lookup_count: 0,
            void_lookup_count: 0,
            validated_names: None,
        };
        let evaluated = tokio::time::timeout(self.options.timeout, evaluation.check_domain(&domain, 0, false)).await;
        let verdict = evaluated
            .unwrap_or_else(|_| Err(EvaluationError::Temporary("evaluation timed out".to_owned())))
            .unwrap_or_else(Verdict::from);
        SpfResult {
            status: verdict.status,
            domain,
            matched_mechanism: verdict.matched_mechanism,
            explanation: verdict.explanation,
            reason: verdict.reason,
            lookup_count: evaluation.lookup_count,
            void_lookup_count: evaluation.void_lookup_count,
        }
    }

    pub async fn check_session(
        &self,
        client_ip: IpAddr,
        helo_domain: &str,
        mail_from: Option<&str>,
    ) -> SpfSessionResult {
        let mail_from = mail_from.filter(|mail_from| !mail_from.is_empty());
        let helo = if mail_from.is_none() || self.options.always_checks_helo {
            self.check(&SpfRequest::for_helo(client_ip, helo_domain)).await
        } else {
            SpfResult {
                domain: helo_domain.to_ascii_lowercase(),
                reason: Some("HELO identity not checked".to_owned()),
                ..SpfResult::default()
            }
        };
        let mail_from = match mail_from {
            Some(mail_from) => Some(self.check(&SpfRequest::for_mail_from(client_ip, helo_domain, mail_from)).await),
            None => None,
        };
        SpfSessionResult { helo, mail_from }
    }
}

impl From<EvaluationError> for Verdict {
    fn from(error: EvaluationError) -> Self {
        let (status, reason) = match error {
            EvaluationError::Temporary(reason) => (SpfStatus::TempError, reason),
            EvaluationError::Permanent(reason) => (SpfStatus::PermError, reason),
        };
        Self { status, reason: Some(reason), ..Self::default() }
    }
}

impl Evaluation<'_> {
    fn check_domain<'s>(
        &'s mut self,
        domain: &'s str,
        depth: usize,
        is_included: bool,
    ) -> BoxFuture<'s, Result<Verdict, EvaluationError>> {
        Box::pin(async move {
            if depth > self.options.max_nesting_depth {
                return Err(EvaluationError::Permanent("include/redirect nesting too deep".to_owned()));
            }

            let Some(record) = self.find_record(domain).await? else {
                let reason = Some(format!("no SPF record for {domain}"));
                return Ok(Verdict { reason, ..Verdict::default() });
            };
            for directive in &record.directives {
                if self.matches(&directive.mechanism, domain, depth).await? {
                    return Ok(self.verdict_of(directive, &record, domain, is_included).await);
                }
            }

            match &record.redirect {
                Some(redirect) if !record.has_all_mechanism() => {
                    self.follow_redirect(redirect, domain, depth, is_included).await
                }
                _ => Ok(Verdict { status: SpfStatus::Neutral, ..Verdict::default() }),
            }
        })
    }

    async fn find_record(&self, domain: &str) -> Result<Option<SpfRecord>, EvaluationError> {
        let response = self.query(domain, RecordType::TXT, "TXT for ").await?;
        let mut records = response.answers.iter().filter_map(|record| record.text()).filter(|text| is_spf_record(text));
        let Some(text) = records.next() else {
            return Ok(None);
        };
        if records.next().is_some() {
            return Err(EvaluationError::Permanent(format!("multiple SPF records for {domain}")));
        }

        SpfRecord::parse(text, self.options.max_record_length)
            .map(Some)
            .map_err(|error| EvaluationError::Permanent(error.to_string()))
    }

    async fn verdict_of(
        &mut self,
        directive: &Directive,
        record: &SpfRecord,
        domain: &str,
        is_included: bool,
    ) -> Verdict {
        let status = directive.status_on_match;
        let explanation = if status == SpfStatus::Fail && !is_included && self.options.evaluates_explanations {
            self.explain(record, domain).await
        } else {
            None
        };
        Verdict { status, matched_mechanism: Some(directive.text.clone()), explanation, reason: None }
    }

    async fn follow_redirect(
        &mut self,
        redirect: &MacroString,
        domain: &str,
        depth: usize,
        is_included: bool,
    ) -> Result<Verdict, EvaluationError> {
        self.count_lookup()?;
        let target = self
            .expand_domain(redirect, domain)
            .await?
            .ok_or_else(|| EvaluationError::Permanent("redirect: invalid target domain".to_owned()))?;
        let verdict = self.check_domain(&target, depth + 1, is_included).await?;
        if verdict.status == SpfStatus::None {
            return Err(EvaluationError::Permanent(format!("redirect target {target} has no SPF record")));
        }

        Ok(verdict)
    }

    async fn matches(&mut self, mechanism: &Mechanism, domain: &str, depth: usize) -> Result<bool, EvaluationError> {
        match mechanism {
            Mechanism::All => Ok(true),
            Mechanism::Ip4(network, prefix) => Ok(is_in_network(self.client_ip, (*network).into(), *prefix)),
            Mechanism::Ip6(network, prefix) => Ok(is_in_network(self.client_ip, (*network).into(), *prefix)),
            Mechanism::Include(target) => self.matches_include(target, domain, depth).await,
            Mechanism::A(target, prefixes) => match self.target(target.as_ref(), domain).await? {
                Some(target) => self.is_address_near_client(&target, *prefixes).await,
                None => Ok(false),
            },
            Mechanism::Mx(target, prefixes) => match self.target(target.as_ref(), domain).await? {
                Some(target) => self.has_exchanger_near_client(&target, *prefixes).await,
                None => Ok(false),
            },
            Mechanism::Ptr(target) => match self.target(target.as_ref(), domain).await? {
                Some(target) => Ok(self.validated_names().await.iter().any(|name| is_within(name, &target))),
                None => Ok(false),
            },
            Mechanism::Exists(target) => match self.target(Some(target), domain).await? {
                Some(target) => self.has_any_ipv4_address(&target).await,
                None => Ok(false),
            },
        }
    }

    async fn target(&mut self, target: Option<&MacroString>, domain: &str) -> Result<Option<String>, EvaluationError> {
        self.count_lookup()?;
        match target {
            Some(target) => self.expand_domain(target, domain).await,
            None => Ok(Some(domain.to_owned())),
        }
    }

    async fn matches_include(
        &mut self,
        target: &MacroString,
        domain: &str,
        depth: usize,
    ) -> Result<bool, EvaluationError> {
        let target = self
            .target(Some(target), domain)
            .await?
            .ok_or_else(|| EvaluationError::Permanent("include: invalid target domain".to_owned()))?;
        match self.check_domain(&target, depth + 1, true).await?.status {
            SpfStatus::Pass => Ok(true),
            SpfStatus::None => Err(EvaluationError::Permanent(format!("include target {target} has no SPF record"))),
            _ => Ok(false),
        }
    }

    async fn is_address_near_client(&mut self, host: &str, prefixes: PrefixLengths) -> Result<bool, EvaluationError> {
        let addresses = self.addresses_of(host).await?;
        if addresses.is_empty() {
            self.count_void_lookup()?;
        }

        Ok(addresses.into_iter().any(|address| prefixes.contain(address, self.client_ip)))
    }

    async fn addresses_of(&self, host: &str) -> Result<Vec<IpAddr>, EvaluationError> {
        let response = self.query(host, self.client_record_type(), "addresses of ").await?;
        Ok(response.answers.iter().filter_map(|record| record.address()).collect())
    }

    async fn has_exchanger_near_client(
        &mut self,
        domain: &str,
        prefixes: PrefixLengths,
    ) -> Result<bool, EvaluationError> {
        let response = self.query(domain, RecordType::MX, "MX for ").await?;
        let mut exchangers: Vec<&MxRecord> =
            response.answers.iter().filter_map(|record| record.mail_exchanger()).collect();
        exchangers.sort_by_key(|record| record.preference);
        let limit = self.options.max_mx_and_ptr_names;
        if exchangers.len() > limit {
            return Err(EvaluationError::Permanent(format!("mx: more than {limit} MX records for {domain}")));
        }

        let mut is_void = exchangers.is_empty();
        for host in exchangers.iter().filter_map(|record| normalize_expanded(&record.exchange)) {
            let addresses = self.addresses_of(&host).await?;
            is_void |= addresses.is_empty();
            if addresses.into_iter().any(|address| prefixes.contain(address, self.client_ip)) {
                return Ok(true);
            }
        }

        if is_void {
            self.count_void_lookup()?;
        }

        Ok(false)
    }

    async fn has_any_ipv4_address(&mut self, name: &str) -> Result<bool, EvaluationError> {
        let response = self.query(name, RecordType::A, "").await?;
        let is_found = response.answers.iter().any(|record| record.address().is_some());
        if !is_found {
            self.count_void_lookup()?;
        }

        Ok(is_found)
    }

    async fn validated_names(&mut self) -> &[String] {
        if self.validated_names.is_none() {
            self.validated_names = Some(self.find_validated_names().await);
        }

        self.validated_names.as_deref().unwrap_or_default()
    }

    async fn find_validated_names(&self) -> Vec<String> {
        let mut validated = Vec::new();
        let Ok(response) = self.query(&reverse_lookup_name(self.client_ip), RecordType::PTR, "").await else {
            return validated;
        };
        let targets = response.answers.iter().filter_map(|record| match &record.data {
            RecordData::Ptr(target) => Some(target),
            _ => None,
        });
        for name in targets.take(self.options.max_mx_and_ptr_names).filter_map(|target| normalize_expanded(target)) {
            let Ok(forward) = self.query(&name, self.client_record_type(), "").await else {
                continue;
            };
            if forward.answers.iter().any(|record| record.address() == Some(self.client_ip)) {
                validated.push(name);
            }
        }

        validated
    }

    async fn expand_domain(
        &mut self,
        macro_string: &MacroString,
        domain: &str,
    ) -> Result<Option<String>, EvaluationError> {
        let limit = self.options.max_expansion_length;
        let context = self.macro_context(macro_string, domain).await;
        let expanded = macro_string
            .expand(&context, limit)
            .ok_or_else(|| EvaluationError::Permanent(format!("macro expansion exceeds {limit} characters")))?;
        Ok(normalize_expanded(&expanded))
    }

    async fn macro_context(&mut self, macro_string: &MacroString, domain: &str) -> MacroContext {
        let mut context = MacroContext::new(&self.request.sender, domain, self.client_ip, &self.request.helo_domain);
        context.receiving_host.clone_from(&self.options.receiving_host);
        context.unix_time = self.unix_time;
        if macro_string.uses_validated_domain() {
            let names = self.validated_names().await;
            let preferred = names.iter().find(|name| is_within(name, domain)).or(names.first());
            if let Some(name) = preferred {
                context.validated_domain.clone_from(name);
            }
        }

        context
    }

    async fn explain(&mut self, record: &SpfRecord, domain: &str) -> Option<String> {
        if let Some(explanation) = &record.explanation
            && let Some(text) = self.fetch_explanation(explanation, domain).await
        {
            return Some(text);
        }

        let fallback = self.options.default_explanation.as_deref()?;
        self.expand_explanation(fallback, domain).await
    }

    async fn fetch_explanation(&mut self, source: &MacroString, domain: &str) -> Option<String> {
        let target = self.expand_domain(source, domain).await.ok()??;
        let response = self.query(&target, RecordType::TXT, "").await.ok()?;
        let mut texts = response.answers.iter().filter_map(|record| record.text());
        let text = texts.next().filter(|text| text.len() <= self.options.max_expansion_length)?;
        if texts.next().is_some() {
            return None;
        }

        self.expand_explanation(text, domain).await
    }

    async fn expand_explanation(&mut self, text: &str, domain: &str) -> Option<String> {
        let explanation = MacroString::parse(text, MacroKind::Explanation).ok()?;
        let context = self.macro_context(&explanation, domain).await;
        explanation
            .expand(&context, self.options.max_explanation_length)
            .filter(|text| text.bytes().all(|b| matches!(b, b' '..=b'~')))
    }

    async fn query(&self, name: &str, record_type: RecordType, subject: &str) -> Result<DnsResponse, EvaluationError> {
        let response = self.dns.query(name, record_type).await.ok().filter(DnsResponse::is_conclusive);
        response.ok_or_else(|| EvaluationError::Temporary(format!("DNS error looking up {subject}{name}")))
    }

    fn client_record_type(&self) -> RecordType {
        if self.client_ip.is_ipv4() { RecordType::A } else { RecordType::AAAA }
    }

    fn count_lookup(&mut self) -> Result<(), EvaluationError> {
        self.lookup_count += 1;
        let limit = self.options.max_lookups;
        if self.lookup_count > limit {
            return Err(EvaluationError::Permanent(format!("too many DNS lookups (limit {limit})")));
        }

        Ok(())
    }

    fn count_void_lookup(&mut self) -> Result<(), EvaluationError> {
        self.void_lookup_count += 1;
        let limit = self.options.max_void_lookups;
        if self.void_lookup_count > limit {
            return Err(EvaluationError::Permanent(format!("too many void DNS lookups (limit {limit})")));
        }

        Ok(())
    }
}

fn is_within(name: &str, domain: &str) -> bool {
    let (name, domain) = (name.to_ascii_lowercase(), domain.to_ascii_lowercase());
    name.strip_suffix(domain.as_str()).is_some_and(|prefix| prefix.is_empty() || prefix.ends_with('.'))
}
