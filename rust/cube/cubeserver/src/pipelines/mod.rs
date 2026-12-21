//! Data Ingestion / Pipelines: visual pipelines of components (sources,
//! transformations, destinations, streams) run by an embedded DuckDB,
//! saved per workspace, run on demand, by schedule or through the API.

pub mod compile;
pub mod custom;
pub mod definition;
pub mod duck;
pub mod engine;
pub mod formats;
pub mod kafka;
pub mod notify;
pub mod partitioned;
pub mod secrets;
pub mod sql_out;
pub mod xml;
pub mod handlers;
pub mod io;
pub mod runner;
pub mod store;
pub mod streaming;
