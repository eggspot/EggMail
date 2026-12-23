use std::sync::{Arc, LazyLock};

use eggmail_auth::arc::{ArcValidator, ArcValidatorOptions};
use eggmail_auth::authentication_results::{AuthenticationResults, MethodResult, read_authserv_id};
use eggmail_auth::dmarc::{DmarcRecord, ReportUri};

use crate::runtime::wait_for;
use crate::same_everywhere::SameEverywhere;
use crate::text::utf8_or_latin1;

const BROKEN_KEY: &str = "v=DKIM1; k=rsa; p=MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAu4uB";

static VALIDATOR: LazyLock<ArcValidator> = LazyLock::new(|| {
    ArcValidator::new(Arc::new(SameEverywhere::with_text(BROKEN_KEY)), ArcValidatorOptions::default())
});

pub(crate) fn run(input: &[u8]) {
    let text = utf8_or_latin1(input);
    if let Err(error) = DmarcRecord::parse(&text) {
        assert!(!error.to_string().is_empty(), "a refused DMARC record needs a reason");
    }

    let _ = ReportUri::parse(&text);
    let _ = text.parse::<MethodResult>();
    let _ = read_authserv_id(&text);
    if let Ok(results) = text.parse::<AuthenticationResults>() {
        assert!(!results.authserv_id.is_empty(), "Authentication-Results without an authserv-id");
    }

    let chain = wait_for(VALIDATOR.validate(input));
    assert!(!chain.is_pass(), "an ARC chain passed although its key is broken");
}
