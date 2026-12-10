//! v7.20 test-speed A — spg-sqlx integration tests
//! merged into one target: one link instead of one per file,
//! libtest parallelises modules in-process.

mod duplicate_name_920;
mod e2e_decimal;
mod e2e_describe_real;
mod e2e_uuid_sqlx;
mod e2e_vector_tsvector;
mod errors_920;
mod fetch;
mod mailrs_round12;
mod mailrs_round20;
mod mailrs_round26;
mod mailrs_round27;
mod mailrs_round28_explain;
mod session_settings_920;
mod smoke;
mod snapshot_routing;
mod types;
