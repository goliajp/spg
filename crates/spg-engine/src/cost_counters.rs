//! Diagnostic counters a test or bench reads to see which path ran.
//!
//! The ones read through `bump_counter!` count only under
//! `perf-counters`; the others count in every build.

use core::sync::atomic::AtomicU64;

/// Materialized-view refreshes that buffered a fan-out of changes.
pub static MATVIEW_FANOUT_BUFFERED: AtomicU64 = AtomicU64::new(0);
/// Materialized-view refreshes that applied a delta.
pub static MATVIEW_DELTA_APPLIED: AtomicU64 = AtomicU64::new(0);
/// Materialized-view refreshes that gave up on a delta and rebuilt.
pub static MATVIEW_DELTA_BAILED: AtomicU64 = AtomicU64::new(0);
/// Aggregate scans that took the sharded parallel path.
pub static PARALLEL_AGG_FIRED: AtomicU64 = AtomicU64::new(0);

/// Assignment sources parsed as text to see whether they name an
/// instant; only a timestamp or timestamptz target asks.
pub static INSTANT_SOURCE_PARSES: AtomicU64 = AtomicU64::new(0);
/// Calls that searched the built-in functions for one a superuser took
/// over; none while no built-in function is taken over.
pub static BUILTIN_TAKEOVER_SCANS: AtomicU64 = AtomicU64::new(0);
/// Texts scanned for a relative date word (`today`, `now`, ...); only a
/// date or time target asks.
pub static RELATIVE_WORD_SCANS: AtomicU64 = AtomicU64::new(0);
/// `pg_proc` rows read while looking up a built-in's overloads by name.
pub static PROC_ROWS_READ: AtomicU64 = AtomicU64::new(0);
/// Calls of a built-in checked against the role's EXECUTE privilege;
/// none while no list could refuse the function.
pub static BUILTIN_ACL_CHECKS: AtomicU64 = AtomicU64::new(0);
/// Names looked up among pgvector's functions.
pub static PGVECTOR_NAME_LOOKUPS: AtomicU64 = AtomicU64::new(0);
/// Built-in names looked up for their number in the function dispatch.
pub static BUILTIN_NAME_LOOKUPS: AtomicU64 = AtomicU64::new(0);
/// MySQL regexp patterns compiled: a literal one in a compiled predicate
/// compiles once for the statement, not once per row.
pub static MYSQL_REGEX_COMPILES: AtomicU64 = AtomicU64::new(0);
/// Texts read as a vector or a halfvec.
pub static VECTOR_TEXT_PARSES: AtomicU64 = AtomicU64::new(0);
/// SQL-standard routine bodies parsed to see what they read, call or
/// hold for a DROP's dependents.
pub static ROUTINE_BODY_PARSES: AtomicU64 = AtomicU64::new(0);
/// Calls of a stored body resolved to the user function they reach.
pub static BODY_CALL_RESOLUTIONS: AtomicU64 = AtomicU64::new(0);
