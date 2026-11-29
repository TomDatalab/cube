//! Federation: DataFusion over driver connections.

pub mod convert;
mod driver;
pub mod source;

pub use driver::{memory_mb_from_env, ChildFactory, FederatedDriver, DEFAULT_MEMORY_MB};
pub use source::{max_rows_from_env, DEFAULT_MAX_ROWS};
