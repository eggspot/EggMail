use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair as _};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use eggmail_core::clock::Clock as _;
use eggmail_testkit::{LoopbackHttp, ManualClock, ReceivedCall, http_response};
use serde_json::{Value, json};
use url::Url;
use url::form_urlencoded::{byte_serialize, parse};

pub(crate) const CLIENT_ID: &str = "egg mail";
pub(crate) const CLIENT_SECRET: &str = "a secret: with+signs/and=more";

type Change = fn(&mut Value);

struct SigningKey {
    id: String,
    pair: EcdsaKeyPair,
}

impl SigningKey {
    fn new(id: &str) -> Self {
        let pair = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_FIXED_SIGNING).expect("a key can be made");
        Self { id: id.to_owned(), pair }
    }

    fn published(&self) -> Value {
        let point = &self.pair.public_key().as_ref()[1..];
        let (x, y) = (URL_SAFE_NO_PAD.encode(&point[..32]), URL_SAFE_NO_PAD.encode(&point[32..]));
        json!({ "kty": "EC", "crv": "P-256", "use": "sig", "alg": "ES256", "kid": self.id, "x": x, "y": y })
    }

    fn token(&self, header: &Value, claims: &Value) -> String {
        let encoded = |part: &Value| URL_SAFE_NO_PAD.encode(part.to_string());
        let signed = format!("{}.{}", encoded(header), encoded(claims));
        let signature = self.pair.sign(&SystemRandom::new(), signed.as_bytes()).expect("the key signs");
        format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature))
    }
}

struct Grant {
    subject: String,
    client_id: String,
    redirect_uri: String,
    nonce: String,
    challenge: String,
}

struct State {
    signing_key: SigningKey,
    published_keys: Vec<Value>,
    grants: HashMap<String, Grant>,
    takes_secret_in_form: bool,
    is_down: bool,
    change_description: Change,
    change_header: Change,
    change_claims: Change,
}

pub(crate) struct FakeOidcProvider {
    http: LoopbackHttp,
    state: Arc<Mutex<State>>,
}

impl FakeOidcProvider {
    pub(crate) async fn start(clock: &Arc<ManualClock>) -> Self {
        let signing_key = SigningKey::new("first");
        let state = Arc::new(Mutex::new(State {
            published_keys: vec![signing_key.published()],
            signing_key,
            grants: HashMap::new(),
            takes_secret_in_form: false,
            is_down: false,
            change_description: |_| {},
            change_header: |_| {},
            change_claims: |_| {},
        }));
        let (clock, answering) = (Arc::clone(clock), Arc::clone(&state));
        let http = LoopbackHttp::answering_with(move |call| {
            Some(locked(&answering).answer(call, clock.now().unix_timestamp()))
        });
        Self { http: http.await, state }
    }

    pub(crate) fn issuer(&self) -> String {
        self.http.url("")
    }

    pub(crate) fn calls_of(&self, path: &str) -> usize {
        self.http.calls().iter().filter(|call| path_of(call) == path).count()
    }

    pub(crate) fn goes_down(&self) {
        locked(&self.state).is_down = true;
    }

    pub(crate) fn comes_back(&self) {
        locked(&self.state).is_down = false;
    }

    pub(crate) fn takes_the_secret_in_the_form(&self) {
        locked(&self.state).takes_secret_in_form = true;
    }

    pub(crate) fn describes_itself_with(&self, change: Change) {
        locked(&self.state).change_description = change;
    }

    pub(crate) fn writes_tokens_with(&self, header: Change, claims: Change) {
        let mut state = locked(&self.state);
        (state.change_header, state.change_claims) = (header, claims);
    }

    pub(crate) fn starts_signing_with(&self, id: &str) {
        locked(&self.state).signing_key = SigningKey::new(id);
    }

    pub(crate) fn publishes_its_key(&self) {
        let mut state = locked(&self.state);
        state.published_keys = vec![state.signing_key.published()];
    }

    pub(crate) fn approve(&self, authorization_url: &str, subject: &str) -> String {
        let url: Url = authorization_url.parse().expect("the address of the provider");
        assert!(authorization_url.starts_with(&self.http.url("/authorize?tenant=1&")), "{authorization_url}");
        let asked: HashMap<String, String> = url.query_pairs().into_owned().collect();
        let of = |name: &str| asked.get(name).unwrap_or_else(|| panic!("no {name} in {asked:?}")).clone();
        assert_eq!((of("response_type").as_str(), of("scope").as_str()), ("code", "openid email profile"));
        assert_eq!(of("code_challenge_method"), "S256");
        let mut state = locked(&self.state);
        let code = format!("code-{}", state.grants.len() + 1);
        let grant = Grant {
            subject: subject.to_owned(),
            client_id: of("client_id"),
            redirect_uri: of("redirect_uri"),
            nonce: of("nonce"),
            challenge: of("code_challenge"),
        };
        state.grants.insert(code.clone(), grant);
        format!("code={code}&state={}", of("state"))
    }
}

impl State {
    fn answer(&mut self, call: &ReceivedCall, now: i64) -> String {
        if self.is_down {
            return http_response(503, "down");
        }

        let issuer = format!("http://{}", call.header("host").expect("a host"));
        let answer = match path_of(call) {
            "/.well-known/openid-configuration" => self.description(&issuer),
            "/keys" => json!({ "keys": self.published_keys }),
            "/token" => match self.redeemed(call) {
                Some(grant) => json!({ "token_type": "Bearer", "id_token": self.id_token(&issuer, &grant, now) }),
                None => return http_response(400, r#"{"error":"invalid_grant"}"#),
            },
            other => panic!("the server asked for {other}"),
        };
        http_response(200, &answer.to_string())
    }

    fn description(&self, issuer: &str) -> Value {
        let method = if self.takes_secret_in_form { "client_secret_post" } else { "client_secret_basic" };
        let mut description = json!({
            "issuer": issuer,
            "authorization_endpoint": format!("{issuer}/authorize?tenant=1"),
            "token_endpoint": format!("{issuer}/token"),
            "jwks_uri": format!("{issuer}/keys"),
            "token_endpoint_auth_methods_supported": [method],
        });
        (self.change_description)(&mut description);
        description
    }

    fn redeemed(&mut self, call: &ReceivedCall) -> Option<Grant> {
        let form: HashMap<String, String> = parse(&call.body).into_owned().collect();
        let sent = |name: &str| form.get(name).map(String::as_str);
        let has_secret = if self.takes_secret_in_form {
            sent("client_id") == Some(CLIENT_ID) && sent("client_secret") == Some(CLIENT_SECRET)
        } else {
            let encoded = |text: &str| byte_serialize(text.as_bytes()).collect::<String>();
            let pair = STANDARD.encode(format!("{}:{}", encoded(CLIENT_ID), encoded(CLIENT_SECRET)));
            let credentials = format!("Basic {pair}");
            call.header("authorization") == Some(credentials.as_str()) && sent("client_secret").is_none()
        };
        let grant = self.grants.remove(sent("code")?)?;
        let challenge = URL_SAFE_NO_PAD.encode(digest(&SHA256, sent("code_verifier")?.as_bytes()));
        let is_right = has_secret
            && sent("grant_type") == Some("authorization_code")
            && sent("redirect_uri") == Some(grant.redirect_uri.as_str())
            && grant.client_id == CLIENT_ID
            && grant.challenge == challenge;
        is_right.then_some(grant)
    }

    fn id_token(&self, issuer: &str, grant: &Grant, now: i64) -> String {
        let mut header = json!({ "alg": "ES256", "typ": "JWT", "kid": self.signing_key.id });
        let mut claims = json!({
            "iss": issuer,
            "sub": grant.subject,
            "aud": CLIENT_ID,
            "iat": now,
            "exp": now + 300,
            "nonce": grant.nonce,
            "email": "somebody.else@example.com",
            "email_verified": true,
        });
        (self.change_header)(&mut header);
        (self.change_claims)(&mut claims);
        self.signing_key.token(&header, &claims)
    }
}

fn path_of(call: &ReceivedCall) -> &str {
    let target = call.request_line.split(' ').nth(1).unwrap_or_default();
    target.split('?').next().unwrap_or_default()
}

fn locked(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}
