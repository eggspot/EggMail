pub mod model;
pub mod parser;
pub mod trust;

pub use model::{AuthenticationResults, InvalidKeyword, MethodResult, ResultProperty};
pub use parser::{InvalidAuthenticationResults, read_authserv_id};
pub use trust::{select_trusted, should_remove_on_ingress};

pub const HEADER_NAME: &str = "Authentication-Results";
