use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::Duration;

use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::hmac;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use eggmail_core::clock::Clock as _;
use eggmail_server::tls::material::pem_of;
use eggmail_testkit::{LoopbackHttp, ManualClock, ReceivedCall};
use rcgen::{
    BasicConstraints, CertificateParams, CertificateSigningRequestParams, DnType, IsCa, Issuer, KeyPair,
    PKCS_ECDSA_P256_SHA256, SanType,
};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use uuid::Uuid;

const DAY: Duration = Duration::from_hours(24);
const NO_ANSWER: u16 = 0;

pub(crate) enum Verdict {
    Valid,
    StillPending,
    Refused(&'static str, String),
    EndsAs(&'static str),
}

pub(crate) struct AskedProof {
    pub(crate) host: String,
    pub(crate) kind: &'static str,
    pub(crate) token: String,
    pub(crate) key_authorization: String,
}

impl AskedProof {
    pub(crate) fn dns_value(&self) -> String {
        url_safe(digest(&SHA256, self.key_authorization.as_bytes()).as_ref())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CertificateMode {
    Normal,
    WrongOrder,
    LeafOnly,
    WrongNames,
    WrongKey,
    Truncated,
    Garbage,
    Empty,
    AlreadyExpired,
    NoLeaf,
}

type Validator = Box<dyn Fn(&AskedProof) -> Verdict + Send>;

pub(crate) struct AuthorityRules {
    pub(crate) validator: Validator,
    pub(crate) validation_polls: u32,
    pub(crate) processing_polls: u32,
    pub(crate) processing_retry_after: Option<u64>,
    pub(crate) finalize_ends_invalid: Option<&'static str>,
    pub(crate) order_turns: Option<&'static str>,
    pub(crate) certificate_mode: CertificateMode,
    pub(crate) reuses_authorizations: bool,
    pub(crate) needs_external_account: bool,
    pub(crate) external_keys: HashMap<String, String>,
    pub(crate) rejected_names: Vec<String>,
    pub(crate) offers_renewal_info: bool,
    pub(crate) renewal_info: Option<String>,
}

impl Default for AuthorityRules {
    fn default() -> Self {
        Self {
            validator: Box::new(|_| Verdict::Valid),
            validation_polls: 1,
            processing_polls: 0,
            processing_retry_after: None,
            finalize_ends_invalid: None,
            order_turns: None,
            certificate_mode: CertificateMode::Normal,
            reuses_authorizations: false,
            needs_external_account: false,
            external_keys: HashMap::new(),
            rejected_names: Vec::new(),
            offers_renewal_info: false,
            renewal_info: None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct AuthorityCall {
    pub(crate) endpoint: &'static str,
    pub(crate) path: String,
    pub(crate) payload: Option<Value>,
    pub(crate) status: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlacedOrder {
    pub(crate) names: Vec<String>,
    pub(crate) replaces: Option<String>,
}

struct KnownAccount {
    key: Value,
    thumbprint: String,
    is_active: bool,
}

struct Order {
    account: usize,
    placed: PlacedOrder,
    authorizations: Vec<usize>,
    status: &'static str,
    error: Option<String>,
    request: Option<CertificateSigningRequestParams>,
    looks_left: u32,
}

struct Authorization {
    account: usize,
    host: String,
    is_wildcard: bool,
    status: &'static str,
    challenges: Vec<Challenge>,
}

struct Challenge {
    kind: &'static str,
    token: String,
    status: &'static str,
    error: Option<Value>,
    looks: u32,
}

struct Refusal {
    status: u16,
    kind: &'static str,
    detail: String,
}

struct Signed {
    header: Value,
    payload: Option<Value>,
    text: String,
    signature: Vec<u8>,
}

struct Script {
    endpoint: &'static str,
    answer: Option<String>,
}

struct State {
    clock: Arc<ManualClock>,
    rules: AuthorityRules,
    nonces: HashSet<String>,
    refused_nonces: u32,
    accounts: Vec<KnownAccount>,
    orders: Vec<Order>,
    authorizations: Vec<Authorization>,
    scripts: Vec<Script>,
    calls: Vec<AuthorityCall>,
    root: Vec<u8>,
    intermediate: Vec<u8>,
    issuer: Issuer<'static, KeyPair>,
}

pub(crate) struct MockAuthority {
    server: LoopbackHttp,
    state: Arc<Mutex<State>>,
}

pub(crate) struct HeldValidation {
    reached: UnboundedReceiver<()>,
    release: mpsc::Sender<()>,
}

impl HeldValidation {
    pub(crate) async fn is_reached(&mut self) {
        self.reached.recv().await.expect("the authority validates a proof");
    }

    pub(crate) fn release(self) {
        self.release.send(()).expect("the authority waits");
    }
}

impl MockAuthority {
    pub(crate) async fn start(clock: Arc<ManualClock>) -> Self {
        let state = Arc::new(Mutex::new(State::new(clock)));
        let answering = Arc::clone(&state);
        let server = LoopbackHttp::answering_with(move |call| state_of(&answering).answer(call)).await;
        Self { server, state }
    }

    pub(crate) fn directory_url(&self) -> String {
        self.server.url("/directory")
    }

    pub(crate) fn change(&self, change: impl FnOnce(&mut AuthorityRules)) {
        change(&mut self.state().rules);
    }

    pub(crate) fn validate_with(&self, validator: impl Fn(&AskedProof) -> Verdict + Send + 'static) {
        self.change(|rules| rules.validator = Box::new(validator));
    }

    pub(crate) fn validate_dns_with(&self, resolve: impl Fn(&str) -> Vec<String> + Send + 'static) {
        self.validate_with(move |proof| {
            let name = format!("_acme-challenge.{}", proof.host);
            let found = resolve(&name);
            if proof.kind != "dns-01" {
                Verdict::Refused("malformed", format!("the {} challenge was answered", proof.kind))
            } else if found.contains(&proof.dns_value()) {
                Verdict::Valid
            } else {
                Verdict::Refused("unauthorized", format!("Incorrect TXT record {found:?} found at {name}"))
            }
        });
    }

    pub(crate) fn hold_validation(&self) -> HeldValidation {
        let (reached, is_reached) = unbounded_channel();
        let (release, is_released) = mpsc::channel();
        self.validate_with(move |_| {
            let _ = reached.send(());
            let _ = tokio::task::block_in_place(|| is_released.recv());
            Verdict::Valid
        });
        HeldValidation { reached: is_reached, release }
    }

    pub(crate) fn answer(&self, endpoint: &'static str, times: usize, answer: Option<String>) {
        let mut state = self.state();
        state.scripts.extend((0..times).map(|_| Script { endpoint, answer: answer.clone() }));
    }

    pub(crate) fn fail(&self, endpoint: &'static str, status: u16, kind: &'static str, detail: &str) {
        self.answer(endpoint, 1, Some(problem(status, kind, detail)));
    }

    pub(crate) fn refuse_nonces(&self, count: u32) {
        self.state().refused_nonces = count;
    }

    pub(crate) fn deactivate_accounts(&self) {
        self.state().accounts.iter_mut().for_each(|account| account.is_active = false);
    }

    pub(crate) fn forget_accounts(&self) {
        self.state().accounts.iter_mut().for_each(|account| account.thumbprint.clear());
    }

    pub(crate) fn known_accounts(&self) -> usize {
        self.state().accounts.iter().filter(|account| !account.thumbprint.is_empty()).count()
    }

    pub(crate) fn calls(&self) -> Vec<AuthorityCall> {
        self.state().calls.clone()
    }

    pub(crate) fn count(&self, endpoint: &str) -> usize {
        self.calls().iter().filter(|call| call.endpoint == endpoint).count()
    }

    pub(crate) fn count_with(&self, endpoint: &str, status: u16) -> usize {
        self.calls().iter().filter(|call| call.endpoint == endpoint && call.status == status).count()
    }

    pub(crate) fn answered_challenges(&self) -> usize {
        self.calls().iter().filter(|call| call.endpoint == "challenge" && call.payload.is_some()).count()
    }

    pub(crate) fn placed_orders(&self) -> Vec<PlacedOrder> {
        self.state().orders.iter().map(|order| order.placed.clone()).collect()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        state_of(&self.state)
    }
}

impl State {
    fn new(clock: Arc<ManualClock>) -> Self {
        let (from, until) = (clock.now() - 3650 * DAY, clock.now() + 3650 * DAY);
        let authority = |name: &str| {
            let mut params = CertificateParams::default();
            params.distinguished_name.push(DnType::CommonName, name);
            params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
            params.use_authority_key_identifier_extension = true;
            (params.not_before, params.not_after) = (from, until);
            (params, KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).expect("a key"))
        };
        let (root_params, root_key) = authority("Mock Root CA");
        let root = root_params.self_signed(&root_key).expect("a root certificate").der().to_vec();
        let root_issuer = Issuer::new(root_params, root_key);
        let (params, key) = authority("Mock Intermediate CA");
        let intermediate = params.signed_by(&key, &root_issuer).expect("an intermediate certificate").der().to_vec();
        Self {
            clock,
            rules: AuthorityRules::default(),
            nonces: HashSet::new(),
            refused_nonces: 0,
            accounts: Vec::new(),
            orders: Vec::new(),
            authorizations: Vec::new(),
            scripts: Vec::new(),
            calls: Vec::new(),
            root,
            intermediate,
            issuer: Issuer::new(params, key),
        }
    }

    fn answer(&mut self, call: &ReceivedCall) -> Option<String> {
        let mut request_line = call.request_line.split(' ');
        let method = request_line.next().unwrap_or_default();
        let path = request_line.next().unwrap_or_default();
        let base = format!("http://{}", call.header("host").unwrap_or_default());
        let (endpoint, id) = endpoint_of(path);
        let signed = if call.header("user-agent").is_none() {
            Err(Refusal::malformed("a request names its client in User-Agent"))
        } else if method == "POST" {
            self.check(call, &format!("{base}{path}")).map(Some)
        } else {
            Ok(None)
        };
        let payload = signed.as_ref().ok().and_then(|signed| signed.as_ref()?.payload.clone());
        let script = self.scripts.iter().position(|script| script.endpoint == endpoint);
        let answer = match (signed, script) {
            (Err(refusal), _) => Some(refusal.render()),
            (Ok(_), Some(index)) => self.scripts.remove(index).answer,
            (Ok(signed), None) => {
                Some(self.handle(endpoint, id, &base, signed).unwrap_or_else(|refusal| refusal.render()))
            }
        };
        let status = answer.as_deref().and_then(|answer| answer.split(' ').nth(1)?.parse().ok()).unwrap_or(NO_ANSWER);
        self.calls.push(AuthorityCall { endpoint, path: path.to_owned(), payload, status });
        let nonce = Uuid::new_v4().simple().to_string();
        let answer = answer?.replacen("\r\n", &format!("\r\nReplay-Nonce: {nonce}\r\n"), 1);
        self.nonces.insert(nonce);
        Some(answer)
    }

    fn check(&mut self, call: &ReceivedCall, url: &str) -> Result<Signed, Refusal> {
        let signed = Signed::parse(&call.body).ok_or_else(|| Refusal::malformed("unparsable JWS"))?;
        if self.refused_nonces > 0 {
            self.refused_nonces -= 1;
            return Err(Refusal::new(400, "badNonce", "JWS has an invalid anti-replay nonce"));
        }

        if !signed.header["nonce"].as_str().is_some_and(|nonce| self.nonces.remove(nonce)) {
            return Err(Refusal::new(400, "badNonce", "JWS has an unknown anti-replay nonce"));
        }

        if signed.header["url"] != url {
            return Err(Refusal::new(401, "unauthorized", "JWS header parameter 'url' does not match the request URL"));
        }

        Ok(signed)
    }

    fn handle(&mut self, endpoint: &str, id: &str, base: &str, signed: Option<Signed>) -> Result<String, Refusal> {
        match endpoint {
            "directory" => return Ok(answer(200, &[], &self.directory(base))),
            "newNonce" => return Ok(answer(200, &[], &Value::Null)),
            "renewalInfo" => {
                let info = self.rules.renewal_info.clone();
                return info.ok_or_else(|| Refusal::new(404, "malformed", "no such certificate"));
            }
            _ => {}
        }

        let signed = signed.ok_or_else(|| Refusal::malformed("a signed request is required"))?;
        if endpoint == "newAccount" {
            return self.new_account(base, &signed);
        }

        let account = self.account_of(base, &signed)?;
        let payload = signed.payload;
        match endpoint {
            "newOrder" => self.new_order(base, account, &payload.unwrap_or_default()),
            "authz" => self.show_authorization(base, account, id),
            "challenge" => self.answer_challenge(base, account, id, payload.is_some()),
            "order" => self.show_order(base, account, id),
            "finalize" => self.finalize(base, account, id, &payload.unwrap_or_default()),
            "certificate" => self.show_certificate(account, id),
            _ => Err(Refusal::new(404, "malformed", "unknown resource")),
        }
    }

    fn directory(&self, base: &str) -> Value {
        let mut directory = json!({
            "newNonce": format!("{base}/new-nonce"),
            "newAccount": format!("{base}/new-account"),
            "newOrder": format!("{base}/new-order"),
            "revokeCert": format!("{base}/revoke"),
            "keyChange": format!("{base}/key-change"),
            "meta": { "externalAccountRequired": self.rules.needs_external_account },
        });
        if self.rules.offers_renewal_info {
            directory["renewalInfo"] = json!(format!("{base}/renewal-info"));
        }

        directory
    }

    fn new_account(&mut self, base: &str, signed: &Signed) -> Result<String, Refusal> {
        let key = &signed.header["jwk"];
        if !signed.is_signed_by(key) {
            return Err(Refusal::malformed("JWS verification error"));
        }

        let payload = signed.payload.clone().unwrap_or_default();
        match &payload["externalAccountBinding"] {
            Value::Null if self.rules.needs_external_account => {
                let detail = "the CA requires an external account binding";
                return Err(Refusal::new(400, "externalAccountRequired", detail));
            }
            Value::Null => {}
            binding => self.check_binding(binding, key)?,
        }

        self.accounts.push(KnownAccount { key: key.clone(), thumbprint: thumbprint_of(key), is_active: true });
        let url = format!("{base}/acct/{}", self.accounts.len() - 1);
        Ok(answer(201, &[("Location", &url)], &json!({ "status": "valid" })))
    }

    fn check_binding(&self, binding: &Value, key: &Value) -> Result<(), Refusal> {
        let binding =
            Signed::parse(binding.to_string().as_bytes()).ok_or_else(|| Refusal::malformed("a bad binding"))?;
        let key_id = binding.header["kid"].as_str().unwrap_or_default();
        let secret = self.rules.external_keys.get(key_id).ok_or_else(|| {
            let detail = format!("the key identifier '{key_id}' of the external account binding is unknown");
            Refusal::new(403, "unauthorized", &detail)
        })?;
        let secret = hmac::Key::new(hmac::HMAC_SHA256, &decoded(secret).expect("a base64url key"));
        hmac::verify(&secret, binding.text.as_bytes(), &binding.signature)
            .map_err(|_| Refusal::new(403, "unauthorized", "the external account binding MAC does not verify"))?;
        if binding.payload.as_ref() == Some(key) {
            Ok(())
        } else {
            Err(Refusal::malformed("the external account binding does not bind this account key"))
        }
    }

    fn account_of(&self, base: &str, signed: &Signed) -> Result<usize, Refusal> {
        let url = signed.header["kid"].as_str().unwrap_or_default();
        let index = url.strip_prefix(&format!("{base}/acct/")).and_then(|id| id.parse::<usize>().ok());
        let account = index.and_then(|index| self.accounts.get(index).map(|account| (index, account)));
        let known = account.filter(|(_, account)| !account.thumbprint.is_empty());
        let (index, account) =
            known.ok_or_else(|| Refusal::new(400, "accountDoesNotExist", "unknown account (kid)"))?;
        if !signed.is_signed_by(&account.key) {
            return Err(Refusal::new(403, "unauthorized", "JWS verification error"));
        }

        if !account.is_active {
            return Err(Refusal::new(403, "unauthorized", "The account has been deactivated"));
        }

        Ok(index)
    }

    fn new_order(&mut self, base: &str, account: usize, payload: &Value) -> Result<String, Refusal> {
        let identifiers = payload["identifiers"].as_array().ok_or_else(|| Refusal::malformed("no identifiers"))?;
        let names: Vec<_> = identifiers.iter().filter_map(|one| one["value"].as_str()).map(str::to_owned).collect();
        if let Some(name) = names.iter().find(|name| self.rules.rejected_names.contains(name)) {
            return Err(Refusal::new(400, "rejectedIdentifier", &format!("The CA will not issue for \"{name}\"")));
        }

        let authorizations = names.iter().map(|name| self.authorization_for(account, name)).collect();
        let replaces = payload["replaces"].as_str().map(str::to_owned);
        self.orders.push(Order {
            account,
            placed: PlacedOrder { names, replaces },
            authorizations,
            status: "pending",
            error: None,
            request: None,
            looks_left: 0,
        });
        let index = self.orders.len() - 1;
        let url = format!("{base}/order/{index}");
        Ok(answer(201, &[("Location", &url)], &self.order_json(base, index)))
    }

    fn authorization_for(&mut self, account: usize, name: &str) -> usize {
        let (host, is_wildcard) = name.strip_prefix("*.").map_or((name, false), |host| (host, true));
        let is_reusable = |one: &Authorization| {
            one.account == account && one.host == host && one.is_wildcard == is_wildcard && one.status == "valid"
        };
        if self.rules.reuses_authorizations
            && let Some(index) = self.authorizations.iter().position(is_reusable)
        {
            return index;
        }

        let kinds: &[&'static str] = if is_wildcard { &["dns-01"] } else { &["http-01", "dns-01"] };
        let challenge = |kind: &&'static str| Challenge {
            kind,
            token: format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple()),
            status: "pending",
            error: None,
            looks: 0,
        };
        let challenges = kinds.iter().map(challenge).collect();
        self.authorizations.push(Authorization {
            account,
            host: host.to_owned(),
            is_wildcard,
            status: "pending",
            challenges,
        });
        self.authorizations.len() - 1
    }

    fn order_json(&mut self, base: &str, index: usize) -> Value {
        self.refresh_order(index);
        let order = &self.orders[index];
        let authorization_urls: Vec<_> =
            order.authorizations.iter().map(|authorization| format!("{base}/authz/{authorization}")).collect();
        let identifiers: Vec<_> =
            order.placed.names.iter().map(|name| json!({ "type": "dns", "value": name })).collect();
        let mut json = json!({
            "status": order.status,
            "identifiers": identifiers,
            "authorizations": authorization_urls,
            "finalize": format!("{base}/finalize/{index}"),
        });
        if order.status == "valid" {
            json["certificate"] = json!(format!("{base}/cert/{index}"));
        }

        if let Some(replaced) = &order.placed.replaces {
            json["replaces"] = json!(replaced);
        }

        if let Some(error) = &order.error {
            json["error"] = problem_json(500, "serverInternal", error);
        }

        json
    }

    fn refresh_order(&mut self, index: usize) {
        let order = &mut self.orders[index];
        if order.status != "pending" {
            return;
        }

        let statuses: Vec<_> = order.authorizations.iter().map(|one| self.authorizations[*one].status).collect();
        if statuses.iter().all(|status| *status == "valid") {
            order.status = self.rules.order_turns.unwrap_or("ready");
        } else if statuses.iter().any(|status| !matches!(*status, "valid" | "pending")) {
            order.status = "invalid";
        }
    }

    fn show_order(&mut self, base: &str, account: usize, id: &str) -> Result<String, Refusal> {
        let index = self.own_order(account, id)?;
        let is_processing = self.orders[index].status == "processing";
        if is_processing {
            self.orders[index].looks_left = self.orders[index].looks_left.saturating_sub(1);
            if self.orders[index].looks_left == 0 {
                self.settle_order(index);
            }
        }

        Ok(self.order_answer(base, index))
    }

    fn settle_order(&mut self, index: usize) {
        let error = self.rules.finalize_ends_invalid;
        self.orders[index].status = if error.is_none() { "valid" } else { "invalid" };
        self.orders[index].error = error.map(str::to_owned);
    }

    fn order_answer(&mut self, base: &str, index: usize) -> String {
        let body = self.order_json(base, index);
        let url = format!("{base}/order/{index}");
        let wait = self.rules.processing_retry_after.filter(|_| body["status"] == "processing");
        match wait.map(|seconds| seconds.to_string()) {
            Some(seconds) => answer(200, &[("Location", &url), ("Retry-After", &seconds)], &body),
            None => answer(200, &[("Location", &url)], &body),
        }
    }

    fn own_order(&self, account: usize, id: &str) -> Result<usize, Refusal> {
        let index =
            id.parse::<usize>().ok().filter(|index| self.orders.get(*index).is_some_and(|one| one.account == account));
        index.ok_or_else(|| Refusal::new(404, "malformed", "no such order"))
    }

    fn show_authorization(&mut self, base: &str, account: usize, id: &str) -> Result<String, Refusal> {
        let index = self.own_authorization(account, id)?;
        self.advance_authorization(index);
        Ok(answer(200, &[], &self.authorization_json(base, index)))
    }

    fn own_authorization(&self, account: usize, id: &str) -> Result<usize, Refusal> {
        let is_own = |index: &usize| self.authorizations.get(*index).is_some_and(|one| one.account == account);
        id.parse().ok().filter(is_own).ok_or_else(|| Refusal::new(404, "malformed", "no such authorization"))
    }

    fn advance_authorization(&mut self, index: usize) {
        let authorization = &mut self.authorizations[index];
        let thumbprint = &self.accounts[authorization.account].thumbprint;
        let is_asked = |challenge: &&mut Challenge| challenge.status == "processing";
        let Some(challenge) = authorization.challenges.iter_mut().find(is_asked) else {
            return;
        };
        challenge.looks += 1;
        if challenge.looks < self.rules.validation_polls {
            return;
        }

        let verdict = (self.rules.validator)(&AskedProof {
            host: authorization.host.clone(),
            kind: challenge.kind,
            token: challenge.token.clone(),
            key_authorization: format!("{}.{thumbprint}", challenge.token),
        });
        match verdict {
            Verdict::Valid => (challenge.status, authorization.status) = ("valid", "valid"),
            Verdict::StillPending => {}
            Verdict::EndsAs(status) => (challenge.status, authorization.status) = ("invalid", status),
            Verdict::Refused(kind, detail) => {
                challenge.error = Some(problem_json(400, kind, &detail));
                (challenge.status, authorization.status) = ("invalid", "invalid");
            }
        }
    }

    fn authorization_json(&self, base: &str, index: usize) -> Value {
        let authorization = &self.authorizations[index];
        let challenges: Vec<_> =
            (0..authorization.challenges.len()).map(|challenge| self.challenge_json(base, index, challenge)).collect();
        json!({
            "status": authorization.status,
            "identifier": { "type": "dns", "value": authorization.host },
            "challenges": challenges,
            "wildcard": authorization.is_wildcard,
        })
    }

    fn challenge_json(&self, base: &str, index: usize, challenge_index: usize) -> Value {
        let challenge = &self.authorizations[index].challenges[challenge_index];
        let mut json = json!({
            "type": challenge.kind,
            "url": format!("{base}/chall/{index}-{challenge_index}"),
            "status": challenge.status,
            "token": challenge.token,
        });
        if let Some(error) = &challenge.error {
            json["error"] = error.clone();
        }

        json
    }

    fn answer_challenge(&mut self, base: &str, account: usize, id: &str, is_answer: bool) -> Result<String, Refusal> {
        let (authorization, challenge) = id.split_once('-').unwrap_or_default();
        let index = self.own_authorization(account, authorization)?;
        let challenge: usize = challenge.parse().map_err(|_| Refusal::malformed("no such challenge"))?;
        let known = &mut self.authorizations[index].challenges[challenge];
        if is_answer {
            if known.status != "pending" {
                return Err(Refusal::malformed("Cannot update challenge, only status pending"));
            }

            known.status = "processing";
        }

        Ok(answer(200, &[], &self.challenge_json(base, index, challenge)))
    }

    fn finalize(&mut self, base: &str, account: usize, id: &str, payload: &Value) -> Result<String, Refusal> {
        let index = self.own_order(account, id)?;
        self.refresh_order(index);
        if self.orders[index].status != "ready" {
            let detail = format!("Order's status (\"{}\") is not acceptable", self.orders[index].status);
            return Err(Refusal::new(403, "orderNotReady", &detail));
        }

        let encoded = payload["csr"].as_str().and_then(decoded).ok_or_else(|| Refusal::malformed("no csr"))?;
        let request = CertificateSigningRequestParams::from_der(&encoded.into())
            .map_err(|error| Refusal::new(400, "badCSR", &format!("the CSR cannot be parsed: {error}")))?;
        let asked: HashSet<_> = request.params.subject_alt_names.iter().filter_map(dns_name).collect();
        let ordered: HashSet<_> = self.orders[index].placed.names.iter().map(String::as_str).collect();
        if asked != ordered {
            return Err(Refusal::new(400, "badCSR", &format!("CSR names {asked:?} differ from {ordered:?}")));
        }

        self.orders[index].request = Some(request);
        self.orders[index].status = "processing";
        self.orders[index].looks_left = self.rules.processing_polls;
        if self.rules.processing_polls == 0 {
            self.settle_order(index);
        }

        Ok(self.order_answer(base, index))
    }

    fn show_certificate(&self, account: usize, id: &str) -> Result<String, Refusal> {
        let order = &self.orders[self.own_order(account, id)?];
        let request = order.request.as_ref().ok_or_else(|| Refusal::malformed("the order has no certificate"))?;
        let mode = self.rules.certificate_mode;
        let names = match mode {
            CertificateMode::WrongNames => vec!["other.service.example".to_owned()],
            _ => order.placed.names.clone(),
        };
        let mut params = CertificateParams::new(names.clone()).expect("DNS names");
        params.distinguished_name.push(DnType::CommonName, names[0].clone());
        params.use_authority_key_identifier_extension = true;
        let now = self.clock.now();
        (params.not_before, params.not_after) = if mode == CertificateMode::AlreadyExpired {
            (now - 3 * DAY, now - DAY)
        } else {
            (now - Duration::from_mins(5), now + 90 * DAY)
        };
        let other_key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).expect("a key");
        let leaf = if mode == CertificateMode::WrongKey {
            params.signed_by(&other_key, &self.issuer)
        } else {
            params.signed_by(&request.public_key, &self.issuer)
        };
        let leaf = pem_of(leaf.expect("a certificate").der());
        let (intermediate, root) = (pem_of(&self.intermediate), pem_of(&self.root));
        let chain = match mode {
            CertificateMode::WrongOrder => intermediate + &leaf,
            CertificateMode::LeafOnly => leaf,
            CertificateMode::Truncated => leaf[..leaf.len() / 2].to_owned(),
            CertificateMode::NoLeaf => intermediate + &root,
            CertificateMode::Garbage => "this is not a certificate\n".to_owned(),
            CertificateMode::Empty => String::new(),
            CertificateMode::Normal
            | CertificateMode::WrongNames
            | CertificateMode::WrongKey
            | CertificateMode::AlreadyExpired => leaf + &intermediate,
        };
        Ok(raw_answer(200, &[], &chain))
    }
}

impl Refusal {
    fn new(status: u16, kind: &'static str, detail: &str) -> Self {
        Self { status, kind, detail: detail.to_owned() }
    }

    fn malformed(detail: &str) -> Self {
        Self::new(400, "malformed", detail)
    }

    fn render(&self) -> String {
        problem(self.status, self.kind, &self.detail)
    }
}

impl Signed {
    fn parse(body: &[u8]) -> Option<Self> {
        let envelope: Value = serde_json::from_slice(body).ok()?;
        let (header, payload) = (envelope["protected"].as_str()?, envelope["payload"].as_str()?);
        let content = if payload.is_empty() { None } else { Some(serde_json::from_slice(&decoded(payload)?).ok()?) };
        Some(Self {
            header: serde_json::from_slice(&decoded(header)?).ok()?,
            payload: content,
            text: format!("{header}.{payload}"),
            signature: decoded(envelope["signature"].as_str()?)?,
        })
    }

    fn is_signed_by(&self, key: &Value) -> bool {
        let coordinate = |name: &str| key[name].as_str().and_then(decoded).unwrap_or_default();
        let point = [vec![4], coordinate("x"), coordinate("y")].concat();
        let key = UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, point);
        key.verify(self.text.as_bytes(), &self.signature).is_ok()
    }
}

pub(crate) fn problem(status: u16, kind: &str, detail: &str) -> String {
    answer(status, &[], &problem_json(status, kind, detail))
}

pub(crate) fn renewal_window(start: OffsetDateTime, end: OffsetDateTime) -> String {
    let text = |time: OffsetDateTime| time.format(&Rfc3339).expect("a time");
    answer(200, &[], &json!({ "suggestedWindow": { "start": text(start), "end": text(end) } }))
}

pub(crate) fn raw_answer(status: u16, headers: &[(&str, &str)], body: &str) -> String {
    let headers: String = headers.iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect();
    format!("HTTP/1.1 {status} Answer\r\n{headers}Content-Length: {}\r\n\r\n{body}", body.len())
}

pub(crate) fn url_safe(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn answer(status: u16, headers: &[(&str, &str)], body: &Value) -> String {
    let body = if body.is_null() { String::new() } else { body.to_string() };
    raw_answer(status, headers, &body)
}

fn problem_json(status: u16, kind: &str, detail: &str) -> Value {
    json!({ "type": format!("urn:ietf:params:acme:error:{kind}"), "detail": detail, "status": status })
}

fn decoded(text: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text).ok()
}

fn dns_name(name: &SanType) -> Option<&str> {
    match name {
        SanType::DnsName(name) => Some(name.as_str()),
        _ => None,
    }
}

fn thumbprint_of(key: &Value) -> String {
    let canonical = format!(r#"{{"crv":{},"kty":{},"x":{},"y":{}}}"#, key["crv"], key["kty"], key["x"], key["y"]);
    url_safe(digest(&SHA256, canonical.as_bytes()).as_ref())
}

fn endpoint_of(path: &str) -> (&'static str, &str) {
    let mut parts = path.trim_start_matches('/').splitn(2, '/');
    let endpoint = match parts.next().unwrap_or_default() {
        "directory" => "directory",
        "new-nonce" => "newNonce",
        "new-account" => "newAccount",
        "new-order" => "newOrder",
        "order" => "order",
        "finalize" => "finalize",
        "authz" => "authz",
        "chall" => "challenge",
        "cert" => "certificate",
        "renewal-info" => "renewalInfo",
        _ => "unknown",
    };
    (endpoint, parts.next().unwrap_or_default())
}

fn state_of(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}
