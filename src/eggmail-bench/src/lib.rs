#![expect(clippy::print_stdout, clippy::print_stderr)]

pub mod arguments;
mod customer;
pub mod load;
mod machine;
pub mod measure;
pub mod pipeline;
pub mod program;
pub mod sink;
pub mod steps;

pub type Failure = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Failure>;
