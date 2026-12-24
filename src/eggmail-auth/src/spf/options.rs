use std::time::Duration;

pub const DEFAULT_EXPLANATION: &str = "domain of %{o} does not designate %{c} as permitted sender";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpfOptions {
    pub max_lookups: usize,
    pub max_void_lookups: usize,
    pub max_mx_and_ptr_names: usize,
    pub max_record_length: usize,
    pub max_expansion_length: usize,
    pub max_explanation_length: usize,
    pub max_nesting_depth: usize,
    pub timeout: Duration,
    pub receiving_host: String,
    pub default_explanation: Option<String>,
    pub evaluates_explanations: bool,
    pub always_checks_helo: bool,
}

impl Default for SpfOptions {
    fn default() -> Self {
        Self {
            max_lookups: 10,
            max_void_lookups: 2,
            max_mx_and_ptr_names: 10,
            max_record_length: 4096,
            max_expansion_length: 4096,
            max_explanation_length: 512,
            max_nesting_depth: 10,
            timeout: Duration::from_secs(20),
            receiving_host: "unknown".to_owned(),
            default_explanation: Some(DEFAULT_EXPLANATION.to_owned()),
            evaluates_explanations: true,
            always_checks_helo: true,
        }
    }
}
