//! SPG execution engine — v0.3 wires the SQL front-end to the in-memory
//! storage layer. Implements `CREATE TABLE`, single-row `INSERT VALUES`, and
//! `SELECT * FROM <table>` (no WHERE yet — that lands in v0.4 alongside
//! expression evaluation against rows).
#![no_std]

extern crate alloc;

// v7.37.9 T3 — `bump_counter!(C)` / `bump_counter!(C, N)` macros for the
// Step VM + aggregate hot-path diagnostic counters. Gated on the
// `perf-counters` feature so release builds pay zero cost; the
// `xtests/dogfood_replay/spg-counter-dump` binary turns the feature on
// to attribute Class A / B / C cascade cost.
#[cfg(not(feature = "perf-counters"))]
#[macro_export]
macro_rules! bump_counter {
    ($c:path) => {{
        let _ = &$c;
    }};
    ($c:path, $n:expr) => {{
        let _ = &$c;
        let _ = &$n;
    }};
}

/// Whether this build counts: `bump_counter!` is a no-op without the
/// `perf-counters` feature. A test that reads the counters asks this
/// rather than inferring it from a probe, because a probe that stops
/// reaching the path it names looks exactly like the feature being off.
pub const PERF_COUNTERS: bool = cfg!(feature = "perf-counters");

#[cfg(feature = "perf-counters")]
#[macro_export]
macro_rules! bump_counter {
    ($c:path) => {{
        $c.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    }};
    ($c:path, $n:expr) => {{
        $c.fetch_add($n, core::sync::atomic::Ordering::Relaxed);
    }};
}

mod acl;
pub mod aggregate;
pub(crate) mod amcheck;
mod auto_counter;
mod baregroup;
pub mod brin;
mod bytebudget;
mod cancel;
mod catalog_deparse;
mod clock;
mod collate;
mod collate_derive;
mod collation_catalog;
mod column_type;
mod constfold;
mod constraints;
mod conversions;
pub mod copy;
pub mod copy_from;
mod cursor;
mod ddl;
pub mod describe;
mod describe_sample;
mod distinct;
mod dml;
mod drop_routine;
mod dump;
mod envelope;
pub mod eval;
mod execute;
mod explain;
mod expr_analysis;
mod expr_index;
mod expr_names;
mod extension;
pub(crate) mod extsort;
mod fk_claims;
mod fn_body;
pub mod fts;
mod fts_de;
mod fts_es;
mod fts_fr;
mod fts_stop;
mod guc_catalog;
#[cfg(feature = "std")]
mod handle;
mod immutable_fn;
mod index_access;
mod index_def;
mod info_schema;
mod info_schema_columns;
mod schema_acl;
mod session_scope;
#[cfg(feature = "std")]
pub use handle::{Section, SectionToken};
#[cfg(feature = "std")]
mod latched_update;
mod section_safety;
mod shared;
mod split_commit;
mod sync;
mod world;

/// 9.0.0 (N23) — every `information_schema` relation PostgreSQL 18.6
/// publishes, for the pin that asks each one whether it answers.
///
/// Public because the pin lives in the e2e crate; the list itself is
/// the module's, read off PG's own `information_schema.columns`.
#[must_use]
pub fn info_schema_relation_names_for_test() -> alloc::vec::Vec<&'static str> {
    info_schema::info_schema_relation_names().collect()
}
mod analyze;
mod epq;
mod host;
mod join;
mod join_using;
mod joinfold;
pub mod json;
pub mod largeobject;
mod limit_expr;
mod lock_waits;
pub mod locks;
mod lru_map;
mod maintenance;
pub mod memoize;
mod mysql_vars;
mod notify;
mod numeric;
mod opclass;
mod orderby;
mod parsort;
mod partition;
pub(crate) mod partition_walks;
pub mod plan_cache;
mod plpgsql;
pub mod publications;
mod qualify;
mod qualorder;
pub mod query_stats;
mod readonly;
pub mod reorder;
mod replay;
mod rls;
mod role_admin;
mod role_directory;
mod row_redo;
mod rules;
pub mod scalarsq_streaming;
mod select;
pub mod selectivity;
mod sequence;
mod sequence_def;
mod session;
mod show;
mod spg_admin;
pub mod sqlstate;
pub mod statistics;
mod stmt_sequences;
pub mod subquery;
pub mod subscriptions;
mod substitute;
mod system_catalog;
mod table_access;
mod table_locks;
pub mod tempstore;
pub mod testkit;
mod transaction;
mod unique_wait;
pub(crate) use transaction::{TxStmtClass, classify_stmt_for_tx};
pub mod triggers;
pub mod users;
mod window;

/// The PostgreSQL version SPG reports, in one place.
///
/// It used to be in four, and they disagreed. Measured on a live server
/// with a PostgreSQL 18.6 client, SPG answered the same question two
/// ways at once:
///
/// ```text
/// startup ParameterStatus   -> 18.4 (spg)
/// pg_settings.setting       -> 18.4 (spg)
/// SHOW server_version       -> 18.4 (SPG-compat)
/// current_setting(...)      -> 18.4 (SPG-compat)
/// ```
///
/// In PostgreSQL those are the same GUC and cannot differ: real 18.6
/// gives `18.6 (Debian 18.6-1.pgdg13+2)` on every one of them. A driver
/// that reads the startup packet and application code that runs `SHOW`
/// were being told different things by the same server.
///
/// A fourth spelling, `18.4 (Debian 18.4-1.pgdg13+1)`, sat in
/// `guc_catalog`'s mirror of PG's parameter table and never surfaced,
/// because `canonical_gucs` wins where the two overlap. It would have
/// surfaced the moment that stopped being true, and it would have
/// claimed SPG was a Debian build of PostgreSQL.
pub const PG_SERVER_VERSION: &str = "18.6 (spg)";

/// `server_version_num` for [`PG_SERVER_VERSION`]. Keep the two in step:
/// `18.6` is `180006`.
pub const PG_SERVER_VERSION_NUM: &str = "180006";

/// What `version()` answers. PostgreSQL adds the platform and the
/// compiler; SPG is neither built the way that string describes nor
/// willing to claim it is, so it stops after the version.
pub const PG_VERSION_STRING: &str = "PostgreSQL 18.6 (spg)";

/// The MySQL version SPG reports, in one place.
///
/// v7.39 — SPG used to advertise an 8.0 lineage, and the reason given
/// was capability negotiation: "so caching_sha2 capable clients don't
/// downgrade preemptively". That fixed SPG to a release line it does not
/// track, and it showed: the handshake said `8.0.0-spg-v…`, `@@version`
/// said `8.0.35-spg`, and `version()` answered `PostgreSQL 18.6 (spg)`
/// -- three answers to one question on one wire, one of them naming the
/// wrong product entirely.
///
/// The rule now is the same one the PG side follows: track the current
/// stable release of the engine SPG claims to be, and keep the
/// differential oracle pinned to the same one
/// (`xtests/oracle/mysql/Dockerfile`, `mysql:9.7.2`). A client that
/// splits on `-` reads `9.7.2`; the suffix says which server answered.
pub const MYSQL_SERVER_VERSION: &str = "9.7.2-spg";

/// v7.40.11 — `@@authentication_policy`, the 9.x replacement for
/// `default_authentication_plugin`.
///
/// MySQL removed the old variable and answers `*,,` here on a stock
/// `mysql:9.7.2`: three comma-separated factors, empty meaning "the
/// compiled-in default", which is `caching_sha2_password` — the plugin
/// SPG's own password verification implements. A client that asks 9.x
/// which plugin a new account gets reads THIS name.
pub const MYSQL_AUTHENTICATION_POLICY: &str = "*,,";

/// What `@@version_comment` / `SHOW VARIABLES LIKE 'version_comment'`
/// answer. MySQL puts its edition here ("MySQL Community Server - GPL");
/// SPG says what it is, which is the one place on this surface where
/// differing from MySQL is the point rather than a defect.
///
/// v7.39 — one constant. `show.rs` said "SPG dual-stack engine" and
/// `eval/functions.rs` said "SPG (MySQL-compatible)": the same question,
/// two answers, in the same pair of files that disagreed about
/// `collation_server` and `version`.
/// v7.39 — the `sql_mode` a fresh MySQL session reports, and it lists
/// only what SPG actually does.
///
/// Two surfaces had two different hard-coded lists (`SHOW VARIABLES`
/// named two flags, `@@sql_mode` three), and both named
/// `NO_ENGINE_SUBSTITUTION` while `ENGINE=NONSUCH` was accepted silently,
/// where MySQL 9.7.2 answers `ERROR 1286 Unknown storage engine`. It was
/// removed from this list, and is back now that the name is checked —
/// see `MYSQL_KNOWN_ENGINES` for what SPG can and cannot honour there.
///
/// Each flag below was verified by running the statement only that flag
/// refuses, against MySQL 9.7.2 and against SPG on the MySQL wire:
///
///   STRICT_TRANS_TABLES          VARCHAR(3) <- 'abcdef'   -> refused
///   NO_ZERO_DATE                 DATE <- '0000-00-00'     -> refused
///   NO_ZERO_IN_DATE              DATE <- '2020-00-05'     -> refused
///   ERROR_FOR_DIVISION_BY_ZERO   INT <- 1/0               -> refused
///
/// v7.39.2 — `ONLY_FULL_GROUP_BY` is listed now because it is enforced
/// now. It was absent rather than claimed-and-ignored, which was the
/// honest state while a bare non-aggregated column was still allowed
/// through; the rule itself already existed as PostgreSQL's, and the
/// dialect had switched it off wholesale rather than reading sql_mode.
/// The order is MySQL's own, and it comes first there.
///
/// This is the DEFAULT only. `SET sql_mode = …` is honoured and read
/// back faithfully, measured on both engines.
/// v7.39 — the engine names a MySQL client may name, read out of
/// MySQL 9.7.2's own `information_schema.ENGINES`:
///
///   ARCHIVE BLACKHOLE CSV FEDERATED InnoDB MEMORY MRG_MYISAM MyISAM
///   ndbcluster ndbinfo PERFORMANCE_SCHEMA
///
/// Only the ones whose `support` is not `NO` are accepted — measured,
/// `ENGINE=FEDERATED` is `ERROR 1286 Unknown storage engine 'FEDERATED'`
/// on 9.7.2 even though the row exists, because that build cannot
/// provide it. Matching is case-insensitive there (`ENGINE=innodb`
/// works) and here.
///
/// SPG has ONE storage engine and stores every table its own way, so it
/// substitutes for all of these. What it can honour is the half that
/// matters to a client: a name MySQL would reject is rejected here too,
/// rather than a typo in a dump silently becoming SPG's storage.
/// v7.39.3 — the directory MySQL reports its charset definitions live
/// in.
///
/// Answered rather than omitted: see the note in `eval/functions.rs`.
/// The path is MySQL 9.7.2's own, measured on the oracle, because
/// 9.7.2 is what SPG answers as; SPG's charsets are compiled in and
/// there is no directory. A claim about the shape of the answer, like
/// `ENGINE=InnoDB` for a table stored SPG's own way.
pub const MYSQL_CHARACTER_SETS_DIR: &str = "/usr/share/mysql-9.7/charsets/";

pub const MYSQL_KNOWN_ENGINES: &[&str] = &[
    "ARCHIVE",
    "BLACKHOLE",
    "CSV",
    "InnoDB",
    "MEMORY",
    "MRG_MYISAM",
    "MyISAM",
    "PERFORMANCE_SCHEMA",
];

pub const MYSQL_DEFAULT_SQL_MODE: &str = "ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION";

pub const MYSQL_VERSION_COMMENT: &str = "SPG dual-stack engine (MySQL-compatible)";

/// What `@@version_compile_os` answers.
///
/// v7.39 — SPG did not have this variable at all, and answered `YES` to
/// `have_ssl`, which MySQL REMOVED in 8.0.26 and 9.7.2 does not answer
/// on either surface (measured). The two go together: one invented a
/// variable the engine does not have, the other was missing one it does.
///
/// The value is derived from the build target rather than hard-coded,
/// because a constant `"Linux"` would be a lie on the macOS testbed this
/// is developed on — and a variable whose whole purpose is to say where
/// the server was built is a poor place to start lying. `no_std` here,
/// so this is `cfg!` rather than `std::env::consts::OS`.
pub const MYSQL_COMPILE_OS: &str = if cfg!(target_os = "linux") {
    "Linux"
} else if cfg!(target_os = "macos") {
    "macos"
} else if cfg!(target_os = "windows") {
    "Win64"
} else if cfg!(target_os = "freebsd") {
    "FreeBSD"
} else {
    "unknown"
};

pub use crate::users::{Role, ScramSecrets, UserError, UserStore};
pub use cancel::{CancelToken, MonotonicNowFn};
/// 9.0.0 — see [`Engine::begin_statement`].
pub use clock::{StatementClock, StatementInputs, statement_reads_the_clock, statement_volatiles};
pub use execute::{RowCells, StreamItem};
/// 9.0.0 — see [`Engine::prepare_select_streaming`].
pub use readonly::PreparedSelect;
pub use replay::SessionImage;
pub use row_redo::StatementUndo;

use bytebudget::*;
pub(crate) use clock::{rewrite_clock_calls, value_to_literal};
use constraints::*;
pub use constraints::{
    ON_CONFLICT_ROW_SCANS, UNIQ_FOLD_CHOSEN, UNIQ_PROBE_CALLS, UNIQ_PROBE_LOCATORS,
    UNIQ_TABLE_FOLDS,
};
use conversions::*;
pub use conversions::{
    format_bigint_2d_text_pub, format_bit_string, format_circle, format_hstore_text, format_inet,
    format_int_2d_text_pub, format_line, format_lseg, format_macaddr, format_macaddr8,
    format_multirange, format_path, format_pg_box, format_pg_lsn, format_point, format_polygon,
    format_range_text, format_text_2d_text_pub,
};
pub(crate) use ddl::{
    canonicalize_set_value, enforce_enum_label, eval_runtime_default_free,
    resolve_column_default_free,
};
pub(crate) use envelope::{EnvelopeParse, build_envelope, split_envelope};
pub use eval::math::{random_state, seed_process_random};
use expr_analysis::*;
pub use expr_index::INDEX_REBUILDS;
pub use index_access::MULTI_EQ_PROBES;
use index_access::*;
use info_schema_columns::synth_information_schema_columns;
pub use join::{ANTI_JOIN_FAST_PATH_FIRED, ANTI_JOIN_FAST_PATH_TRIED};
pub(crate) use orderby::{
    OrderKey, apply_offset_and_limit, apply_offset_and_limit_tagged, build_order_keys,
    canonical_value_repr, cmp_multi_key, expand_group_by_all, order_by_value_cmp,
    order_by_value_cmp_in, render_histogram_bounds, resolve_order_by_position,
    sort_values_for_histogram, topk_trim, value_cmp, value_to_f64,
};
pub use select::{DISTINCT_DUP_DROPPED, PROJ_DIRECT_FIRE, PROJ_ROW_BUILT, SCAN_PATH_ENTERED};
pub(crate) use select::{build_projection, infer_column_types, value_to_order_key};
pub use sequence::{LOGGED_CALL_NEEDLES, MUTATING_CALL_NEEDLES};
pub(crate) use show::render_create_table;
pub use subquery::{
    BATCHED_SCALAR_FALL_THROUGH_COUNT, BATCHED_SCALAR_KEYED_FIRE_COUNT,
    BATCHED_SCALAR_KEYED_PROBE_COUNT, EXISTS_BATCH_FALL_THROUGH_COUNT, EXISTS_BATCH_FIRE_COUNT,
    EXISTS_PULLUP_BAIL_INNER_FROM, EXISTS_PULLUP_BAIL_INNER_SHAPE,
    EXISTS_PULLUP_BAIL_MULTICOL_DISABLED, EXISTS_PULLUP_BAIL_NO_CORR, EXISTS_PULLUP_BAIL_NO_WHERE,
    EXISTS_PULLUP_BAIL_RESIDUAL_NOT_INNER, EXISTS_PULLUP_BAIL_UNIQUE_KEY_MISSING,
    EXISTS_PULLUP_CANDIDATE_COUNT, EXISTS_PULLUP_FIRE_COUNT, EXISTS_PULLUP_MULTICOL_DISABLE,
    PULLUP_LIMIT1_FIRE_COUNT, SCALARSQ_PK_PROBE_FIRED, ScalarPkProbeFastPath,
    expr_tree_has_subquery,
};
pub(crate) use subquery::{build_in_list_set, collect_scalar_subqueries, expr_has_subquery};
pub use substitute::substitute_placeholders;
use substitute::*;
use system_catalog::*;
use window::*;

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

// v7.16.0 — re-export the parsed-statement AST so downstream
// crates (spg-embedded → spg-sqlx) don't need a direct dep on
// spg-sql for the prepare/bind handle.
pub use spg_sql::ast::{SelectStatement, Statement as ParsedStatement};
// v7.37.15 Phase B — re-export the visibility primitives for engine
// callers so the per-row MVCC types live behind one stable name
// (`spg_engine::Snapshot` / `spg_engine::RowHeader`) instead of every
// caller threading through `spg_storage::snapshot::*` directly.
pub use spg_storage::RowChange;
pub use spg_storage::row_header::{RowHeader, XMAX_ALIVE, XMIN_FROZEN};
pub use spg_storage::snapshot::{
    AllCommitted, InProgressSet, Snapshot, XactStatus, XactStatusOracle,
};

/// v7.37.15 (Phase C.2) — the engine is its own visibility oracle.
/// Scans hold `&Engine` while reading, so a scan site can pass `self`
/// as the [`XactStatusOracle`] alongside its [`Snapshot`] when the
/// visibility gate migrates from `visible` to `visible_with_status`
/// (next Phase C step). Delegates to [`Engine::xact_status`].
impl XactStatusOracle for Engine {
    fn status(&self, version: u64) -> XactStatus {
        self.xact_status(version)
    }
}
// v7.37.14 (A2.5-stub) — re-export the silent-FOR-UPDATE telemetry
// helper through the engine surface so downstream wrappers
// (spg-embedded / spg-embedded-tokio / spgctl) and their tests
// don't need a direct `spg-sql` dep.
use spg_sql::parser::ParseError;
pub use spg_sql::silent_for_update_count;
use spg_storage::{Catalog, ColumnSchema, Row, StorageError};

use crate::eval::EvalError;

/// Result of executing one statement.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum QueryResult {
    /// DDL or DML succeeded.
    ///
    /// `affected` is the row count for `INSERT` and 0 elsewhere.
    /// `modified_catalog` tells the server whether this statement
    /// caused the *committed* catalog to change — it's the signal to
    /// snapshot/audit. False for `BEGIN`/`ROLLBACK`, false for writeful
    /// statements executed inside a transaction (those only touch the
    /// shadow), and true for `COMMIT` and for writes outside a TX.
    CommandOk {
        affected: usize,
        modified_catalog: bool,
    },
    /// `SELECT` returned a (possibly empty) row set.
    Rows {
        columns: Vec<ColumnSchema>,
        rows: Vec<Row<'static>>,
    },
}

/// All errors the engine can return.
///
/// Marked `#[non_exhaustive]` from v7.5.0 onward: external `match`
/// must include a `_` arm so new variants in subsequent v7.x releases
/// are not breaking changes.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum EngineError {
    Parse(ParseError),
    Storage(StorageError),
    Eval(EvalError),
    /// Front-end accepted a construct that the v0.x executor doesn't support.
    Unsupported(String),
    /// 9.0.0 — an error that knows where in the statement it happened.
    ///
    /// PostgreSQL reports a character position for errors the engine
    /// raises from places that hold no reference to the text, and the
    /// host's fallback — read a quoted name out of the message and find
    /// it — cannot answer them, because the token PostgreSQL points at is
    /// not in the message. `ALTER TABLE t ADD CONSTRAINT c UNIQUE USING
    /// INDEX <not unique>` is the first: measured on 18.6 the caret sits
    /// on `CONSTRAINT`, and the message names the index.
    ///
    /// The SQLSTATE and the wire message are the inner error's; only the
    /// position is added.
    At {
        token: spg_sql::ast::SrcToken,
        inner: alloc::boxed::Box<EngineError>,
    },
    /// `BEGIN` while another transaction is already open.
    TransactionAlreadyOpen,
    /// `COMMIT` / `ROLLBACK` with no active transaction.
    NoActiveTransaction,
    /// v7.38 (read01 P3.26) — a statement other than COMMIT / ROLLBACK /
    /// ROLLBACK TO SAVEPOINT was issued after an earlier statement in the
    /// same transaction failed. PG aborts the whole transaction on the
    /// first error and rejects everything until it is ended (SQLSTATE
    /// 25P02); this mirrors that so partial work can't slip through.
    InFailedTransaction,
    /// v7.39 (round 299, E3 Phase 2) — a row lock is held by another
    /// transaction and the policy is `Wait`.
    ///
    /// Its own variant, not an `Unsupported` string: the SERVER has to
    /// recognise it to retry, and it cannot block inside the engine
    /// write lock — doing so would stop the whole server, including the
    /// transaction whose commit would release the lock.
    LockWouldBlock,
    /// v7.40.12 — a `SERIALIZABLE READ ONLY DEFERRABLE` transaction is
    /// waiting for a snapshot it can run against without serialization
    /// failures, which means waiting for every concurrent SERIALIZABLE
    /// read-write transaction to finish. Like `LockWouldBlock`, the WAIT
    /// cannot happen inside the engine lock -- that would stop the very
    /// connection whose COMMIT ends it -- so the engine reports this and
    /// the host retries after the guard drops.
    ///
    /// Measured on PG 18.6: the wait is cancelled by `statement_timeout`
    /// and NOT by `lock_timeout`.
    DeferrableWouldBlock,
    /// v7.39 (round 299) — granting the wait would close a wait-for
    /// cycle. PG's 40P01.
    LockDeadlock,
    /// v7.38 (read01 P4.02) — a scalar / row subquery used as an
    /// expression returned more than one row. PG raises this as
    /// SQLSTATE 21000 (CARDINALITY_VIOLATION) with a fixed message.
    CardinalityViolation,
    /// v7.37.17 (Phase E3) — a REPEATABLE READ / SERIALIZABLE commit
    /// found a write-write conflict with a concurrently-committed
    /// transaction (a row this tx wrote was deleted/updated by another
    /// committed writer, or a unique key this tx inserted was taken).
    /// PG raises SQLSTATE 40001; the client retries the transaction.
    /// The failing COMMIT rolls the transaction back, like PG.
    SerializationFailure(String),
    /// v4.0 sentinel: `execute_readonly` got a statement that
    /// mutates engine state (INSERT / CREATE / BEGIN / COMMIT / …).
    /// The caller should retake the write lock and dispatch through
    /// `execute(&mut self)` instead.
    WriteRequired,
    /// v4.2: a SELECT would have returned more rows than the
    /// configured `max_query_rows` cap. Carries the cap.
    RowLimitExceeded(usize),
    /// v7.30.3 (mailrs round-26): a SELECT's join/filter
    /// materialisation would have held more (approximate) heap
    /// bytes than the configured `max_query_bytes` cap. The row
    /// cap above counts rows; this counts bytes, because one row
    /// can be a multi-MB mail body — 1000 fat rows pressure the
    /// host long before any row ceiling trips. Carries the cap.
    QueryBytesExceeded(usize),
    /// v4.5: cooperative cancellation — the host (server's
    /// per-query watchdog) set the cancel flag while a long-running
    /// SELECT / UPDATE / DELETE was scanning rows. The partial work
    /// is discarded; the caller should surface this as a timeout
    /// to the client.
    Cancelled,
    /// v7.39 (round 318, V51) — MySQL `KILL <id>` naming an id no live
    /// connection carries. MariaDB 11: `ERROR 1094 (HY000) Unknown thread
    /// id: N`.
    UnknownThreadId(u32),
    /// v7.39 (round 318, V51) — MySQL `KILL <own id>`. The connection
    /// really is killed; MariaDB reports it to the victim as
    /// `ERROR 1927 (70100) Connection was killed` and closes.
    ConnectionKilled,
    /// v7.38 Epic P (panic isolation): a panic unwound out of
    /// statement execution and was caught at the engine's
    /// `execute_*` boundary (see `execute_in_with_cancel`). The
    /// in-flight transaction's shadow was discarded (rollback) and
    /// the engine left consistent; the caller sees this ordinary
    /// error instead of a crashed process / poisoned lock. NOTE:
    /// under the release `panic = "abort"` profile the process
    /// aborts before any unwind, so this variant only ever surfaces
    /// in dev/test (`panic = "unwind"`) — and in production once a
    /// later slice flips the release profile to unwind.
    Internal(String),
    /// 9.2.0 — the statement writes the committed database (a sequence, a
    /// trigger, a user function, DDL…) and was started in a read section,
    /// where it may not. It did nothing; run it again in a write section
    /// (`Engine::enter_write`). A host that never detaches its engine's
    /// world never sees this.
    NeedsWriteSection,
    /// 9.2.0 (N4) — the statement writes only rows of these tables
    /// (catalog keys), stamped with its transaction's version, and was
    /// started in a read section. It did nothing; run it again in a row
    /// section over them (`Engine::enter_rows`), or in a write section.
    NeedsRowSection(Vec<String>),
    /// 8.0.3 — an error a PL/pgSQL block raised and no handler caught,
    /// with the SQLSTATE PG gives it: `P0001` for `RAISE EXCEPTION`, or the
    /// code of whatever the block's statement failed with. It used to reach
    /// clients as `42000` and `DO: trigger function "DO": RAISE EXCEPTION
    /// "boom"`, where PG sends `P0001` and `boom`.
    Raised {
        /// 9.0.0 — owned, because `RAISE … SQLSTATE '<code>'` lets the
        /// block choose one and PostgreSQL echoes whatever it wrote.
        sqlstate: alloc::borrow::Cow<'static, str>,
        message: String,
    },
}

impl EngineError {
    /// 9.0.0 — the statement token this error points at, when it points at
    /// one: the reference whose name could not be resolved. `None` for an
    /// error with no place in the statement, and for one raised about a
    /// reference the engine synthesised itself.
    ///
    /// PostgreSQL reports a character position for every such error and
    /// psql draws its caret there; SPG reported none (sentori's §3.27).
    /// The host maps the token to a character offset with
    /// `spg_sql::parser::syntax_error_position`, which re-tokenizes — a
    /// cold path, which is why the token and not the offset is carried.
    #[must_use]
    pub fn error_token(&self) -> Option<usize> {
        match self {
            Self::Eval(
                eval::EvalError::ColumnNotFound { token, .. }
                | eval::EvalError::QualifiedColumnNotFound { token, .. }
                | eval::EvalError::UnknownQualifier { token, .. }
                // 9.0.0 — a predicate that is not boolean points at where
                // the predicate starts, which is where PostgreSQL's caret
                // sits (measured on 18.6 for a column, a qualified column,
                // a cast and a bare literal).
                | eval::EvalError::NotBoolean { token, .. },
            ) => token.index(),
            Self::At { token, inner } => token.index().or_else(|| inner.error_token()),
            _ => None,
        }
    }
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::At { inner, .. } => inner.fmt(f),
            Self::Parse(e) => write!(f, "parse: {e}"),
            Self::Storage(e) => write!(f, "storage: {e}"),
            Self::Eval(e) => write!(f, "eval: {e}"),
            Self::Unsupported(s) => write!(f, "unsupported: {s}"),
            Self::TransactionAlreadyOpen => f.write_str("a transaction is already open"),
            Self::NoActiveTransaction => f.write_str("no active transaction"),
            Self::LockWouldBlock => f.write_str("row is locked by another transaction"),
            Self::DeferrableWouldBlock => {
                f.write_str("deferrable transaction is waiting for a safe snapshot")
            }
            Self::LockDeadlock => f.write_str("deadlock detected"),
            Self::InFailedTransaction => f.write_str(
                "current transaction is aborted, commands ignored until end of transaction block",
            ),
            Self::CardinalityViolation => {
                f.write_str("more than one row returned by a subquery used as an expression")
            }
            Self::SerializationFailure(detail) => {
                // v7.39 (round 552) — PG has TWO wordings under 40001 and
                // they mean different things: "concurrent update" for a
                // write-write conflict, "read/write dependencies among
                // transactions" for the antidependency a SERIALIZABLE
                // transaction hits. A detail that already carries PG's
                // own sentence is passed through rather than nested
                // inside the other one.
                if detail.starts_with("could not serialize access") {
                    f.write_str(detail)
                } else {
                    write!(
                        f,
                        "could not serialize access due to concurrent update: {detail}"
                    )
                }
            }
            Self::WriteRequired => {
                f.write_str("statement requires a write lock (use execute, not execute_readonly)")
            }
            Self::RowLimitExceeded(n) => {
                write!(f, "query exceeded max_query_rows={n}")
            }
            Self::QueryBytesExceeded(n) => {
                write!(
                    f,
                    "query materialisation exceeded max_query_bytes={n} (set SPG_MAX_QUERY_BYTES to raise, 0 to disable)"
                )
            }
            Self::Cancelled => f.write_str("query cancelled (timeout or client request)"),
            Self::UnknownThreadId(id) => write!(f, "Unknown thread id: {id}"),
            Self::ConnectionKilled => f.write_str("Connection was killed"),
            Self::Internal(s) => write!(f, "internal error: {s}"),
            Self::NeedsWriteSection => {
                write!(f, "the statement must run with the database held alone")
            }
            Self::NeedsRowSection(tables) => {
                write!(
                    f,
                    "the statement must run with {} latched",
                    tables.join(", ")
                )
            }
            Self::Raised { message, .. } => f.write_str(message),
        }
    }
}

impl From<ParseError> for EngineError {
    fn from(e: ParseError) -> Self {
        Self::Parse(e)
    }
}
impl From<StorageError> for EngineError {
    fn from(e: StorageError) -> Self {
        Self::Storage(e)
    }
}
impl From<EvalError> for EngineError {
    fn from(e: EvalError) -> Self {
        Self::Eval(e)
    }
}

/// The execution engine. Holds the catalog and (later) other server-scope
/// state. `Engine::new()` is intentionally cheap so callers can construct one
/// per database, per test.
/// Function pointer that returns "now" as microseconds since Unix
/// epoch. The engine is `no_std`, so it can't reach for `std::time`
/// itself — callers (`spg-server`, the sqllogictest runner) inject a
/// concrete implementation. `None` means `NOW()` / `CURRENT_*` raise
/// `Unsupported`.
pub type ClockFn = fn() -> i64;

/// Backing store for `SPG_TEST_FIXED_CLOCK_MICROS` (test-mode GUC).
/// Only ever written when that GUC is set; production engines never
/// touch it.
pub(crate) static FIXED_CLOCK_MICROS: core::sync::atomic::AtomicI64 =
    core::sync::atomic::AtomicI64::new(0);

pub(crate) fn fixed_clock_from_env() -> i64 {
    FIXED_CLOCK_MICROS.load(core::sync::atomic::Ordering::Relaxed)
}

/// v7.39 (pg_stat knife A) — host-provided live connection count for
/// `pg_stat_database.numbackends`.
pub type BackendCountFn = fn() -> u32;

/// v7.39 (read01 pgstatfuncs.c) — host-provided identity of the CALLING
/// connection for `pg_backend_pid()` / the pg_stat_activity self-join.
/// The host reads a connection-thread-local set at session start; the
/// no_std engine just calls through. `None` (embedded) → pid 1.
pub type BackendPidFn = fn() -> u32;

/// v7.39 (round 476) — the WAL's current byte position, as a PG LSN.
///
/// `pg_current_wal_lsn()` answered the literal `0/0` forever, so every
/// monitor watching WAL progress or replication lag saw an instance that
/// had never written anything. SPG's WAL is a file and its length IS an
/// LSN in every sense a monitor uses one: monotonic, byte-denominated, and
/// comparable — `pg_wal_lsn_diff` over two samples gives real bytes.
///
/// `None` (embedded, or a server started without a WAL) keeps `0/0`, which
/// is the honest answer there: nothing is being written.
pub type WalLsnFn = fn() -> u64;

/// v7.39 (round 318, V51) — host-provided connection control. `terminate`
/// false = cancel the target's running statement (PG `pg_cancel_backend`,
/// MySQL `KILL QUERY`); true = also close the connection (PG
/// `pg_terminate_backend`, MySQL `KILL CONNECTION`). Returns whether a
/// connection with that id exists — the engine has no registry of its own,
/// so the answer has to come from the host that accepted the sockets.
/// `None` (embedded, no connections) ⇒ nothing to signal.
pub type BackendSignalFn = fn(pid: u32, terminate: bool) -> bool;

pub use tempstore::{SpillStats, TempRun, TempRunFactory, TempStoreError};

/// v7.39 (tz epic) — host-injected IANA timezone lookups (the no_std
/// engine can't read the system zoneinfo directory; spg-tzif is the
/// std-side implementation). All instants are MICROSECONDS.
/// UTC offset (µs east) of a zone at a UTC instant; None = unknown zone.
/// v7.39 (round 534) — the compiled-in default PG18 reports for a
/// configuration parameter, for the wire's own SHOW shortcut.
///
/// The pgwire layer answers `SHOW <name>` from a small canned list
/// before the statement ever reaches the engine, so it needs the same
/// inventory the engine reads or the two disagree — which they did:
/// `SHOW fsync` over the wire returned an empty row.
#[must_use]
pub fn pg_guc_boot_value(name: &str) -> Option<&'static str> {
    crate::guc_catalog::guc_boot_value(name)
}

pub type TzOffsetFn = fn(&str, i64) -> Option<i64>;
/// Local wall-clock µs -> UTC µs with PG's DST disambiguation.
pub type TzLocalizeFn = fn(&str, i64) -> Option<i64>;
/// Canonical zone spelling ("asia/tokyo" -> "Asia/Tokyo").
pub type TzCanonFn = fn(&str) -> Option<alloc::string::String>;
/// Zone designation ("JST", "EDT") at a UTC instant.
pub type TzAbbrevFn = fn(&str, i64) -> Option<alloc::string::String>;
/// v7.39 (round 502) — every zone the host knows at a UTC instant, as
/// `(name, abbrev, utc_offset_secs, is_dst)`.
///
/// Backs `pg_timezone_names`. SPG resolved named zones correctly — round
/// 502 measured DST boundaries byte-identical to PG18 — but could not
/// LIST them, so a client populating a timezone picker got "relation
/// pg_timezone_names does not exist". The data was there, only
/// unlistable. No hook, or a host with no tzdata, yields an empty view
/// rather than an error: that is what such a host honestly has.
pub type TzAllFn =
    fn(i64) -> alloc::vec::Vec<(alloc::string::String, alloc::string::String, i64, bool)>;

/// v7.39 (tz epic) — per-statement snapshot of the session TimeZone,
/// consumed per-VALUE by the timestamptz renderers (a DST zone's
/// offset depends on the instant being rendered).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum SessionTz {
    Utc,
    /// Fixed offset, µs east.
    Fixed(i64),
    /// IANA zone + the host lookups.
    Named(alloc::string::String, TzOffsetFn, TzAbbrevFn),
}

impl SessionTz {
    #[must_use]
    pub fn is_utc(&self) -> bool {
        matches!(self, Self::Utc) || matches!(self, Self::Fixed(0))
    }

    /// Offset (µs east) at a UTC instant.
    #[must_use]
    pub fn offset_at(&self, utc_micros: i64) -> i64 {
        match self {
            Self::Utc => 0,
            Self::Fixed(off) => *off,
            Self::Named(zone, f, _) => f(zone, utc_micros).unwrap_or(0),
        }
    }

    /// Designation for the non-ISO DateStyle suffix: a named zone's
    /// abbreviation at the instant; None for UTC/fixed (callers spell
    /// "UTC" / "+09" themselves).
    #[must_use]
    pub fn abbrev_at(&self, utc_micros: i64) -> Option<alloc::string::String> {
        match self {
            Self::Named(zone, _, f) => f(zone, utc_micros),
            _ => None,
        }
    }
}

/// Function pointer that produces 16 cryptographically random bytes.
/// Like `ClockFn`, the engine is `no_std` and can't reach for /dev/urandom
/// itself — host (`spg-server`) injects an OS-backed source. `None`
/// means SQL-driven `CREATE USER` falls back to a deterministic salt
/// derived from the username (acceptable in tests; the server always
/// installs a real RNG so production paths never see this).
pub type SaltFn = fn() -> [u8; 16];

/// v4.5 cooperative cancellation token. A long-running SELECT /
/// UPDATE / DELETE checks `is_cancelled` at row-loop checkpoints
/// and bails with `EngineError::Cancelled`. The host
/// (`spg-server`) creates an `AtomicBool` per query, spawns a
/// watchdog thread that sets it after `SPG_QUERY_TIMEOUT_MS`,
/// and passes it via `execute_with_cancel` / `execute_readonly_with_cancel`.
///
/// `CancelToken::none()` is a no-op — used by the legacy `execute`
/// and `execute_readonly` entry points so existing callers don't
/// change.
/// v4.41.1 opaque transaction handle. Returned by `Engine::alloc_tx_id`,
/// threaded through `Engine::execute_in` so dispatch can identify which
/// in-flight TX a statement belongs to. `IMPLICIT_TX` is the reserved
/// slot every legacy caller — engine self-tests, spg-cli, spg-embedded,
/// startup replay — implicitly uses through the unchanged
/// `Engine::execute(sql)` API. v4.41.1 keeps at most one active slot at
/// runtime (dispatch holds `engine.write()` across the wrap, same as
/// v4.34); the map shape is here to let v4.42 turn on N in-flight
/// implicit TXs without reshuffling the engine internals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TxId(pub u64);

/// Reserved slot used by `Engine::execute(sql)` — the legacy single-
/// global-shadow path. New `alloc_tx_id` handles start at 1.
pub const IMPLICIT_TX: TxId = TxId(0);

/// v6.7.3 — default segment-size threshold used by `COMPACT COLD
/// SEGMENTS` when no explicit target is supplied. Segments whose
/// `OwnedSegment::bytes().len()` is **strictly** less than this
/// value are eligible to merge. spg-server reads
/// `SPG_COMPACTION_TARGET_SEGMENT_BYTES` to override.
pub const COMPACTION_TARGET_DEFAULT_BYTES: u64 = 4 * 1024 * 1024;

/// Per-slot transaction state. Held inside `tx_catalogs[tx_id]` for the
/// lifetime of a BEGIN..COMMIT (or BEGIN..ROLLBACK) window. Drops when
/// the TX commits (its `catalog` is moved over `Engine.catalog`) or
/// rolls back (slot removed, catalog discarded).
#[derive(Debug, Default, Clone)]
struct TxState {
    /// The TX's shadow copy of the catalog. Started as a clone of
    /// `Engine.catalog` at BEGIN time; writes flow into it; COMMIT
    /// installs it over `Engine.catalog`. `Catalog::clone()` is O(1)
    /// since v4.40 (`PersistentVec` rows + `PersistentBTreeMap` indices).
    catalog: Catalog,
    /// 9.2.0 — the committed catalog `catalog` was last aligned with (at
    /// BEGIN, then at each rebase). COMMIT merges the registries outside
    /// the table map three ways against it.
    aligned: Catalog,
    /// 9.2.0 — the committed user store `users` was copied from.
    users_start: Option<alloc::sync::Arc<crate::users::UserStore>>,
    /// v7.37 (round 828) — the TX's shadow copy of the user store, made by
    /// its first role DDL and merged in at COMMIT, so `BEGIN; CREATE ROLE
    /// r; ROLLBACK` leaves no role. Other sessions and the auth path read
    /// the committed store: an uncommitted role can neither log in nor be
    /// seen elsewhere.
    users: Option<crate::users::UserStore>,
    /// Per-TX savepoint stack. Each entry pairs the savepoint name with
    /// a clone of `catalog` (and of the role shadow, which subtransactions
    /// roll back too) at the moment `SAVEPOINT <name>` fired.
    /// `ROLLBACK TO <name>` restores from the entry and pops everything
    /// after it; `RELEASE <name>` discards the entry and everything
    /// after; COMMIT/ROLLBACK clears the whole stack.
    savepoints: Vec<(String, Catalog, Option<crate::users::UserStore>)>,
    /// v7.40.12 — the host opened this transaction itself, to wrap a
    /// multi-statement script. PG does not warn when a `BEGIN` lands
    /// inside its own implicit block, and does warn inside an explicit
    /// one; both measured on PG 18.6. The engine cannot tell the two
    /// apart on its own — the wire says so with
    /// [`Engine::mark_tx_implicit`] right after it opens the wrap.
    opened_implicitly: bool,
    /// v7.40.12 — this transaction's OWN isolation level, read/write
    /// mode and DEFERRABLE property. The engine also keeps a session
    /// copy of each, which is what one connection reads about itself;
    /// these are what OTHER connections' transactions have to be judged
    /// by, and a `SERIALIZABLE READ ONLY DEFERRABLE` reader has to judge
    /// them: it waits until no concurrent SERIALIZABLE read-write
    /// transaction is in flight.
    isolation: spg_sql::ast::IsolationLevel,
    read_only: bool,
    deferrable: bool,
    /// v7.37.15 (Phase E) — cached MVCC snapshot for REPEATABLE
    /// READ / SERIALIZABLE. Captured at `exec_begin` time when the
    /// session's `current_isolation_level` is RR/SER; read paths
    /// inside the TX use this snapshot rather than calling
    /// `Engine::current_snapshot` per statement, so a row that
    /// becomes visible mid-tx (because another writer committed)
    /// is NOT exposed to this tx — preserving RR's invariant.
    ///
    /// `None` for READ COMMITTED (default): each statement gets a
    /// fresh snapshot via `current_snapshot()`.
    cached_snapshot: Option<spg_storage::snapshot::Snapshot>,
    /// v7.37.17 (Phase E2 — RC rebase) — tables this tx has run DML
    /// against. The per-statement rebase extracts/replays write-sets
    /// only for these (see `maybe_rc_rebase`).
    touched_tables: alloc::collections::BTreeSet<String>,
    /// v7.39 (round 552) — tables this tx has READ. PG's SIREAD locks,
    /// at table granularity: the coarse end of the same idea, and what
    /// PG itself falls back to when its per-tuple lock memory runs out.
    ///
    /// A SERIALIZABLE tx aborts at COMMIT if any table it read was
    /// written by a transaction that committed after its snapshot —
    /// the read/write antidependency SI cannot see. Coarse granularity
    /// means SPG aborts some transactions PG would let through; it
    /// never lets through one PG would abort.
    read_tables: alloc::collections::BTreeSet<String>,
    /// v7.39 (round 552) — was THIS transaction opened SERIALIZABLE?
    ///
    /// `Engine::current_isolation_level` is one field for the whole
    /// engine, not part of the per-session bag, so with two connections
    /// open one transaction's COMMIT resets it under the other's feet —
    /// the shared-engine leak rounds 279 and 283 chased through session
    /// state and advisory locks. The level a transaction runs at has to
    /// live on the transaction.
    serializable: bool,
    /// The engine's commit sequence when this tx began.
    begin_commit_seq: u64,
    /// 8.0.3 — the clock at BEGIN. `now()`, `current_timestamp` and
    /// `transaction_timestamp()` read this for the whole transaction, as
    /// PG's do; see `clock::ClockAt`.
    xact_start_micros: Option<i64>,
    /// 9.2.0 — the session that opened this transaction: whose settings
    /// its `tx_gucs` hold the before-values of.
    session: u32,
    /// v7.39 (round 494) — has anything asked for this shadow catalog
    /// MUTABLY since BEGIN?
    ///
    /// COMMIT installs the shadow over the committed catalog, so a
    /// transaction that changed nothing must install nothing — otherwise
    /// it reverts whatever other sessions committed while it was open.
    /// `touched_tables` cannot answer this: it records DML targets for the
    /// rebase, and a `SELECT lo_write(…)` classifies read-only while
    /// mutating (the large-object pins caught exactly that).
    ///
    /// Set in `active_catalog_mut`, the single place a `&mut Catalog` is
    /// handed out. A caller that takes the mutable handle without writing
    /// merely keeps the old install behaviour, so the flag errs toward
    /// installing.
    shadow_dirty: bool,
    /// v7.39 (round 298) — this transaction is in the aborted state.
    ///
    /// Per SLOT. It used to be one flag on the shared `Engine`, guarded
    /// by `in_transaction()` — the GLOBAL "is any transaction open"
    /// test. So an autocommit statement that failed while a DIFFERENT
    /// connection happened to hold a transaction set the flag, and
    /// every other connection was then refused with 25P02. Round 283
    /// fixed seven sites of this exact shape in the server; this one is
    /// in the engine and was missed.
    aborted: bool,
    /// v7.39 (round 288) — `SET CONSTRAINTS … {DEFERRED|IMMEDIATE}`
    /// override for this transaction. `None` = each constraint uses
    /// its own declared timing; `Some(true)` = every DEFERRABLE one is
    /// deferred; `Some(false)` = every one is immediate.
    constraints_deferred: Option<bool>,
    /// v7.39 (round 308) — per-constraint overrides from the NAMED form
    /// of `SET CONSTRAINTS`. Consulted before `constraints_deferred`, so
    /// `ALL DEFERRED` followed by `fk_a IMMEDIATE` leaves fk_a immediate
    /// and everything else deferred. An `ALL` form clears this map,
    /// which is what makes a later blanket setting win — PG resets the
    /// whole set the same way.
    constraints_deferred_by_name: BTreeMap<String, bool>,
    /// v7.37.17 — the tx executed a statement whose effect on the
    /// shadow catalog can't be expressed as a versioned row write-set
    /// (DDL, COPY, anything unclassified). The rebase would lose it,
    /// so the tx degrades to its frozen BEGIN-time view (SI) for the
    /// rest of its life — the pre-E2 behaviour, honestly kept.
    rebase_poisoned: bool,
    /// v7.37.17 — statements successfully run inside this tx. The
    /// first statement sees the BEGIN-time clone unchanged (it IS the
    /// latest base at that point); rebasing starts from the second.
    stmts_run: u32,
    /// v7.39 (round 196) — the engine `commit_epoch` this tx last
    /// rebased against (BEGIN seeds it). When the epoch hasn't moved,
    /// no other path committed to the base catalog, so the
    /// per-statement RC rebase — whose write-set extraction is a full
    /// scan of every touched table — is skipped entirely. The r196
    /// wire panel traced tx_batch's 2.8× LOSS to exactly that scan
    /// running before EVERY in-tx statement (~200 µs/stmt on a
    /// 20k-row table, 58× the statement itself). Over-incrementing
    /// the epoch is safe (an extra rebase is only slower, never
    /// wrong); missing an increment would be a correctness bug, so
    /// the epoch bumps on every completed non-tx statement.
    rebased_at_epoch: u64,
    /// v7.37.17 (Phase E4 fix) — (old RowId → new RowId) pairs recorded
    /// by every in-place UPDATE this tx ran, keyed by table (RowIds are
    /// per-relation). An UPDATE's write-set is tombstone(old) +
    /// insert(new); when a rebase skips a CONFLICTING tombstone (the
    /// row was updated/deleted by a concurrently-committed tx), the
    /// paired insert must be dropped too — otherwise the row
    /// DUPLICATES (caught by the E4 isolation matrix).
    update_pairs: alloc::collections::BTreeMap<
        String,
        Vec<(
            spg_storage::row_header::RowId,
            spg_storage::row_header::RowId,
        )>,
    >,
    /// 9.2.0 (S1) — the host logs this transaction as the rows it commits,
    /// not as its statements (see `row_redo`).
    row_redo: bool,
    /// 9.2.0 (N4) — the transaction writes its row versions into the
    /// committed tables, hidden from others by its writer versions being in
    /// flight, instead of into a copy of the database (`catalog` is then
    /// empty). See `in_place`.
    in_place: bool,
    /// 9.2.0 (N4) — for an in-place transaction, its open savepoints, each
    /// with the writer version its writes carry, innermost last.
    place_savepoints: Vec<(String, u64)>,
    /// 9.2.0 (N4) — its versions have stamped rows of the committed tables
    /// (it began in place), so ending it without committing takes them
    /// back there, even after it moved to a copy.
    stamped_world: bool,
    /// 9.2.0 — for each table and the columns of a deferred foreign key,
    /// the keys this transaction's rows took there: rows it inserted, and
    /// rows it updated that key's columns of. COMMIT checks those rows,
    /// and only those, as PostgreSQL does.
    deferred_fk_keys:
        alloc::collections::BTreeMap<(String, Vec<usize>), alloc::collections::BTreeSet<String>>,
    /// 9.2.0 — tables a statement wrote while one of their PK/UNIQUE
    /// constraints was deferred: COMMIT checks those. `touched_tables`
    /// leaves MERGE out, so a MERGE's duplicate committed.
    deferred_uc_tables: alloc::collections::BTreeSet<String>,
}

/// v7.11.0 — frozen read-only view of the engine's committed state.
/// Constructed via [`Engine::clone_snapshot`]. Holds clones of the
/// catalog, statistics, clock function, and row-cap config — the
/// four fields the `execute_readonly` path actually reads. Cheap to
/// `Clone` (each clone shares the underlying `PersistentVec` row
/// storage; only the trie root pointers copy). Send + Sync so a
/// snapshot can be moved across `tokio::task::spawn_blocking`
/// boundaries without coordination.
///
/// The contract: a snapshot reflects the engine's state at the
/// moment `clone_snapshot()` returned. Subsequent writes to the
/// engine are NOT visible. Callers who need fresher data take a
/// new snapshot.
#[derive(Debug, Clone)]
pub struct CatalogSnapshot {
    catalog: Catalog,
    statistics: statistics::Statistics,
    clock: Option<ClockFn>,
    max_query_rows: Option<usize>,
}

/// CoW-1 (v7.34) — frozen view of the *persisted* committed engine
/// state. Carries every field the `snapshot()` envelope serializes;
/// v7.39 (round 279) — the per-CONNECTION state, parked while another
/// connection holds the engine.
///
/// The server runs ONE shared `Engine` behind a `RwLock`
/// (`ServerState.engine`, built once at startup), so everything the
/// engine called "session state" was in fact process-wide and leaked
/// between clients: two connections saw each other's prepared
/// statements, and one client's `SET sql_mode` re-dialected another's
/// string literals. PG scopes all of this per session.
///
/// Rather than thread a session handle through every call site, the
/// engine keeps the ACTIVE session's state in its own fields — so the
/// ~40 existing `self.sess().session_params` / `self.sess().backslash_escapes` uses
/// are untouched — and swaps the whole bag when the caller announces a
/// different session. Embedded hosts never announce one and stay on
/// session 0 forever, exactly as before.
/// v7.38.18 (C12) — one row of MySQL's diagnostics area.
///
/// The three columns `SHOW WARNINGS` returns, and the numbers are
/// MySQL's own: `1265` for a truncated value, `1366` for an integer
/// column given something that is not one. Measured on 9.7.2 rather
/// than looked up, because an errno a client switches on has to be
/// the errno it would have seen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MysqlWarning {
    /// `Warning`, `Error` or `Note` — the `Level` column.
    pub level: &'static str,
    /// MySQL's error code.
    pub code: u16,
    /// The message, worded as MySQL words it.
    pub message: String,
}

#[derive(Debug)]
pub(crate) struct SessionBag {
    pub(crate) session_params: BTreeMap<String, String>,
    pub(crate) backslash_escapes: bool,
    /// v7.39 (round 470) — is the MySQL session in a strict `sql_mode`?
    ///
    /// MariaDB's default includes `STRICT_TRANS_TABLES`, so this starts
    /// true; `SET sql_mode=''` (or any list without a STRICT_ flag) turns
    /// it off and a value that would otherwise raise is bent to fit
    /// instead — the same conversion `INSERT IGNORE` uses.
    pub(crate) mysql_strict: bool,
    /// v7.39 — is `ANSI_QUOTES` in this session's `sql_mode`?
    ///
    /// It decides whether `"…"` opens an identifier or a string. SPG
    /// behaved as though it were always set, which is PostgreSQL's rule
    /// applied to a MySQL session: `SELECT "abc"` answered
    /// `column "abc" does not exist` where MySQL 9.7.2 answers `abc`.
    /// MySQL's default `sql_mode` does not carry it, so this starts
    /// false — and unlike [`SessionBag::mysql_strict`], false IS the
    /// zero value.
    pub(crate) mysql_ansi_quotes: bool,
    /// v7.39 — does this session speak MySQL at all?
    ///
    /// `backslash_escapes` was carrying this too, and the two come
    /// apart: `SET sql_mode='NO_BACKSLASH_ESCAPES'` turns the escapes
    /// off, which by that test stopped the session being MySQL. Harmless
    /// until something else asked — and `"…"` asks, so a MySQL session
    /// that had turned escapes off got PostgreSQL's identifier rule
    /// back. Set once by the mysql-wire on connect, and by any
    /// `SET sql_mode`, which only a MySQL client or a mysqldump preamble
    /// sends.
    ///
    /// v7.39.2 — the wider conflation is gone: every "is this session
    /// MySQL" question in the engine reads THIS flag now, and only the
    /// lexer reads `backslash_escapes`. Measured on MySQL 9.7.2, the
    /// conflation turned `SET sql_mode='NO_BACKSLASH_ESCAPES'` — which
    /// is what you set to make a dump portable — into a full exit from
    /// the dialect: `LENGTH('中')` answered 1 instead of 3, `'A'='a'`
    /// answered 0 instead of 1, `1/0` raised instead of answering NULL,
    /// `DIV` stopped parsing, and `VERSION()` began with 'P'.
    pub(crate) speaks_mysql: bool,
    /// v7.39.2 — is `ONLY_FULL_GROUP_BY` in this session's `sql_mode`?
    ///
    /// MySQL's DEFAULT list carries it, and SPG's MySQL dialect ignored
    /// it: `SELECT g, v FROM t GROUP BY g` answered an arbitrary row's
    /// `v` per group where MySQL 9.7.2 answers `ERROR 1055`. The rule
    /// SPG needs was already there — it is PostgreSQL's, enforced on
    /// the PG side and switched off wholesale for the dialect.
    ///
    /// Starts TRUE, because MySQL's default has it. `SET sql_mode` to a
    /// list without it restores the loose behaviour, which is also
    /// MySQL's.
    pub(crate) mysql_only_full_group_by: bool,
    /// v7.38.18 (C12) — the MySQL diagnostics area: what the last
    /// warning-generating statement bent, ready for `SHOW WARNINGS`
    /// and `@@warning_count`.
    ///
    /// The value-bending half has been byte-for-byte MySQL's since
    /// v7.39 round 470 — `INSERT INTO t (i, s) VALUES ('abc', 'toolong')`
    /// stores `0` and `'too'` exactly as MySQL 9.7.2 does. What was
    /// missing is that MySQL TELLS you: `Warning 1265 Data truncated
    /// for column 's' at row 1`. An application that checks
    /// `@@warning_count` after an insert had no way to learn that its
    /// data had been changed.
    ///
    /// Cleared by the next statement that can produce warnings, which
    /// is MySQL's rule; `SHOW WARNINGS` and `SELECT @@warning_count`
    /// read it without clearing.
    pub(crate) mysql_warnings: Vec<MysqlWarning>,
    pub(crate) prepared_statements: BTreeMap<String, PreparedSqlStatement>,
    /// v7.39 (round 499) — the value `nextval` last returned IN THIS
    /// SESSION, per sequence, and which sequence that was.
    ///
    /// PG defines `currval` and `lastval` as session-local: they answer
    /// the number THIS session was given, and error with 55000 ("not yet
    /// defined in this session") when it has not called `nextval`. They
    /// are deliberately not the sequence's current value — another
    /// session may have advanced it since, and reading that would hand
    /// back a number this session never owned, which is what a caller
    /// then uses as a foreign key.
    ///
    /// Measured before this (`iso_session` T1/T2): `currval` answered in
    /// a connection that had never called `nextval`, and `lastval`
    /// answered across connections, because the tracking lived on the
    /// shared engine rather than in the bag.
    pub(crate) seq_currvals: BTreeMap<String, i64>,
    pub(crate) last_sequence_used: Option<String>,
    /// v7.39 (round 553) — the isolation level THIS connection is
    /// running at.
    ///
    /// It lived on the shared engine, so it leaked both ways between
    /// connections. Measured over pgwire against PG18: connection B
    /// opened a plain BEGIN and `SHOW transaction_isolation` answered
    /// `serializable` — A's level; and A, still inside its SERIALIZABLE
    /// block, then read `read committed`, because B's COMMIT reset the
    /// field under it. PG answers `read committed` and `serializable`
    /// throughout. So a transaction that asked for SERIALIZABLE ran at
    /// READ COMMITTED and one that asked for nothing ran at
    /// SERIALIZABLE, purely because another connection was busy.
    ///
    /// Round 552 saw the same field give way and worked around it by
    /// putting the level on the TRANSACTION; this puts the session's
    /// own copy where the rest of its state already lives — the place
    /// r306's comment says every piece of per-connection state belongs
    /// so it never gets a process-wide version to regress from.
    pub(crate) current_isolation_level: spg_sql::ast::IsolationLevel,
    /// v7.39 (round 306) — open large-object descriptors. Per session
    /// from the start, deliberately: r277/r279/r283 each landed a piece
    /// of per-connection state on the process-wide engine first and had
    /// to be unpicked afterwards, so this one never gets a process-wide
    /// version to regress from. PG additionally scopes descriptors to
    /// the transaction, so the table is emptied at COMMIT / ROLLBACK.
    pub(crate) lo_descriptors: BTreeMap<i32, LargeObjectDescriptor>,
    /// Next descriptor number to hand out. PG starts at 0 and counts up
    /// within a transaction, restarting once the transaction ends.
    pub(crate) lo_next_fd: i32,
    /// v7.39 (round 321, V54) — open server-side cursors. They lived on
    /// the shared engine until now, i.e. in ONE namespace for every
    /// connection: two clients could not both `DECLARE c`, a `FETCH`
    /// could read another client's rows, and `CLOSE ALL` closed
    /// everybody's.
    pub(crate) cursors: BTreeMap<String, cursor::OpenCursor>,
    /// v7.39 (round 347, M2) — MySQL's `LAST_INSERT_ID()`. Per SESSION
    /// from the start (r277/r279/r283 each paid for landing per-connection
    /// state on the shared engine first): one connection's insert must not
    /// be readable as another's. MariaDB, measured: a fresh session reads
    /// 0; an insert that generates an AUTO_INCREMENT value sets it to the
    /// FIRST one generated; a statement that generates none — an explicit
    /// id, an UPDATE, a DELETE, a plain table — leaves it alone.
    pub(crate) last_insert_id: core::sync::atomic::AtomicI64,
    /// v7.39 (round 426) — MySQL's `ROW_COUNT()`. Per SESSION like
    /// `last_insert_id`. MariaDB, measured: a DML statement leaves the
    /// number of rows it CHANGED (an UPDATE that matched but changed
    /// nothing leaves 0); a SELECT leaves -1; DDL leaves 0. A FRESH
    /// session reads 0 (measured), not -1.
    pub(crate) row_count: i64,
    /// v7.39 (round 430) — MySQL USER variables (`SET @x = 5`). Per
    /// SESSION like `last_insert_id` / `row_count`; its own namespace,
    /// separate from the `@@` session parameters. Reading an unset one
    /// answers NULL, as MariaDB does.
    pub(crate) user_vars: BTreeMap<String, spg_storage::Value<'static>>,
    /// v7.39 (round 436) — the logical names of this session's TEMPORARY
    /// tables. Each is stored in the catalog under a per-session prefix; this
    /// set is what says "resolve `t` to my temp one" and what `end_session`
    /// walks to drop them.
    pub(crate) temp_tables: alloc::collections::BTreeSet<String>,
    /// v7.39 (round 469) — the session's TEMPORARY sequences and views, by
    /// logical name. Separate sets because dropping one at session end has
    /// to name the catalog map it lives in.
    pub(crate) temp_sequences: alloc::collections::BTreeSet<String>,
    pub(crate) temp_views: alloc::collections::BTreeSet<String>,
    /// v7.38.18 (C12) — the diagnostics area of the statement that is
    /// running RIGHT NOW, which is not the one a read returns. MySQL 9
    /// answers `SELECT @@warning_count` with the PREVIOUS statement's
    /// count and only then replaces the visible set with its own (a
    /// second read in a row therefore answers 0). Producers fill this;
    /// [`Engine::dispatch_stmt_inner`] publishes it into
    /// `mysql_warnings` when the statement ends. Never live across
    /// statements, so it is not part of [`SessionBag`].
    pub(crate) mysql_stmt_warnings: Vec<MysqlWarning>,
    /// v7.39 — is the open transaction read-only. `BEGIN READ ONLY` was
    /// parsed and discarded, so the mode existed only in the SQL text and
    /// every write inside such a transaction was accepted and committed.
    pub(crate) current_tx_read_only: bool,
    /// v7.40.12 — the open transaction's DEFERRABLE property, reported
    /// by `transaction_deferrable`. Parsed and dropped until now, so
    /// `BEGIN DEFERRABLE; SHOW transaction_deferrable` answered `off`
    /// where PG 18.6 answers `on`.
    pub(crate) current_tx_deferrable: bool,
    /// v7.39 (GUC knife 3) — parsed DateStyle / IntervalStyle /
    /// extra_float_digits, kept in lockstep with `session_params` so
    /// renderers don't re-parse GUC text per cell.
    pub(crate) render_style: crate::eval::RenderStyle,
    /// v7.14.0 — when `SET FOREIGN_KEY_CHECKS=0` is in effect
    /// (mysqldump preamble), the FK existence + arity check at
    /// CREATE TABLE time is deferred. FKs referencing a
    /// not-yet-existing parent land in `pending_foreign_keys`
    /// keyed by child table; `SET FOREIGN_KEY_CHECKS=1` drains
    /// the queue and resolves each FK against the now-complete
    /// catalog. Empty by default; the queue is drained on every
    /// `RESET ALL` too.
    pub(crate) foreign_key_checks: bool,
    pub(crate) pending_foreign_keys:
        Vec<(alloc::string::String, spg_sql::ast::ForeignKeyConstraint)>,
    /// v7.39 (read01 round 46) — NOTICEs raised by the statement now
    /// executing. PG emits a NoticeResponse whenever an `IF EXISTS` /
    /// `IF NOT EXISTS` clause makes it skip work ("table \"t\" does not
    /// exist, skipping"). The engine appends the PG-worded text here;
    /// the caller drains it with [`Engine::take_notices`] after each
    /// statement (pgwire turns each into an 'N' message, embedded
    /// callers can ignore or surface them). Cleared at the start of
    /// every statement so a notice never leaks into the next one.
    pub(crate) pending_notices: Vec<Notice>,
    /// 9.0.0 (A4b) — the `CONTEXT:` line the last statement's error
    /// carries, when it was raised inside a PL/pgSQL body.
    ///
    /// PostgreSQL ends such an error with
    /// `CONTEXT:  PL/pgSQL function inline_code_block line 3 at RAISE`
    /// and SPG sent the ERROR alone, so a client could see that
    /// something failed but not where inside the function. It rides here
    /// rather than on `EngineError` for the same reason the NOTICEs do:
    /// one channel per statement, read by the wire on its way out.
    pub(crate) pending_error_context: Option<String>,
    /// v6.3.0 — engine-level plan cache. Caches the post-`prepare()`
    /// `Statement` keyed on SQL text. In-memory only — does NOT ride
    /// the snapshot envelope (rebuilt on demand after restart).
    pub(crate) plan_cache: plan_cache::PlanCache,
    /// 9.2.0 — what this session's unqualified names resolve against,
    /// kept in lockstep with the settings it is derived from and installed
    /// on the thread whenever the thread acts for this session. See
    /// `spg_storage::name_context`.
    pub(crate) names: alloc::sync::Arc<spg_storage::name_context::NameContext>,
    /// v7.39 (round 222) — channels this session LISTENs on. Never
    /// serialized. Until 9.2.0 one set served every connection, so a
    /// notification went to every connection once anyone listened.
    pub(crate) listen_channels: BTreeSet<String>,
    /// 9.2.0 — the shared plan epoch this session's plan cache is
    /// current with; see `Shared::plan_epoch`.
    pub(crate) plan_epoch_seen: u64,
    /// 9.2.0 — bumped by every change to what `session_image` reads
    /// (`Engine::sess_settings_mut`), and the value last published to
    /// `Shared::session_images`. A new session starts one ahead, so it
    /// is published the first time its handle leaves a section.
    pub(crate) settings_gen: u64,
    pub(crate) published_gen: u64,
    /// v7.39 (round 222) — NOTIFYs raised inside the current transaction,
    /// held until COMMIT (PG: transactional delivery, deduplicated within
    /// the tx); dropped at ROLLBACK.
    pub(crate) tx_pending_notifies: Vec<(String, String)>,
}

/// A slot of [`Engine`]'s session table.
#[derive(Debug)]
pub(crate) struct SessionEntry {
    pub(crate) id: u32,
    pub(crate) bag: SessionBag,
}

/// 9.2.0 — a committed notification and who is to receive it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoutedNotification {
    /// The channel it was sent on.
    pub channel: String,
    /// Its payload; empty when `NOTIFY` gave none.
    pub payload: String,
    /// The session that sent it — PostgreSQL reports its backend pid.
    pub sender: u32,
    /// The sessions listening on `channel` when it was delivered. Only
    /// they receive it.
    pub listeners: Vec<u32>,
}

impl SessionBag {
    /// 9.2.0 — this session's cache was brought up to date with plan
    /// epoch `epoch` - 1 plus the eviction that made it `epoch`. A cache
    /// that had not caught up with an earlier epoch keeps its stale mark
    /// and clears at its next lookup.
    pub(crate) fn saw_plan_epoch(&mut self, epoch: u64) {
        if self.plan_epoch_seen + 1 == epoch {
            self.plan_epoch_seen = epoch;
        }
    }
}

impl Default for SessionBag {
    /// v7.39 — hand-written because ONE field's correct fresh value is not
    /// its zero value, and `#[derive(Default)]` handed every new
    /// connection the wrong one.
    ///
    /// `set_current_session` creates a bag on first sight with
    /// `unwrap_or_default()`, so a fresh MySQL connection began with
    /// `mysql_strict = false` — non-strict — while `@@sql_mode` told it
    /// `STRICT_TRANS_TABLES`. Measured over the MySQL wire before the
    /// fix: `VARCHAR(3) <- 'abcdef'` stored `'abc'` and `TINYINT <- 999`
    /// stored `127`, both silently, both reported as success. Data lost,
    /// with a receipt saying the session was strict.
    ///
    /// The field's own doc has said "this starts true" since round 470.
    /// That was true of the Engine's constructors and never of the bag.
    ///
    /// Every other field was checked one by one: empty collections,
    /// `false` for `backslash_escapes` (the PG dialect IS the default),
    /// zero counters and `IsolationLevel::ReadCommitted` are all correct
    /// as zero values. Writing this out by hand is what makes the next
    /// field with a non-zero default land here instead of at a call site.
    fn default() -> Self {
        Self {
            mysql_strict: true,
            mysql_ansi_quotes: false,
            speaks_mysql: false,
            mysql_only_full_group_by: true,
            session_params: BTreeMap::new(),
            backslash_escapes: false,
            mysql_warnings: Vec::new(),
            prepared_statements: BTreeMap::new(),
            seq_currvals: BTreeMap::new(),
            last_sequence_used: None,
            current_isolation_level: spg_sql::ast::IsolationLevel::ReadCommitted,
            lo_descriptors: BTreeMap::new(),
            lo_next_fd: 0,
            cursors: BTreeMap::new(),
            last_insert_id: core::sync::atomic::AtomicI64::new(0),
            row_count: 0,
            user_vars: BTreeMap::new(),
            temp_tables: alloc::collections::BTreeSet::new(),
            temp_sequences: alloc::collections::BTreeSet::new(),
            temp_views: alloc::collections::BTreeSet::new(),
            mysql_stmt_warnings: Vec::new(),
            current_tx_read_only: false,
            current_tx_deferrable: false,
            render_style: crate::eval::RenderStyle::default(),
            foreign_key_checks: true,
            pending_foreign_keys: Vec::new(),
            pending_notices: Vec::new(),
            pending_error_context: None,
            plan_cache: plan_cache::PlanCache::new(),
            listen_channels: BTreeSet::new(),
            plan_epoch_seen: 0,
            settings_gen: 1,
            published_gen: 0,
            tx_pending_notifies: Vec::new(),
            names: alloc::sync::Arc::new(spg_storage::name_context::NameContext::new()),
        }
    }
}

/// v7.39 (round 306) — one open large-object descriptor.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LargeObjectDescriptor {
    pub(crate) oid: u32,
    /// Byte offset the next read / write starts at.
    pub(crate) pos: u64,
    /// Whether the descriptor was opened with `INV_WRITE`. Reads need no
    /// permission at all in PG — a write-only descriptor reads fine —
    /// so only this half is worth remembering.
    pub(crate) writable: bool,
}

/// v7.39 (round 277) — one SQL-level prepared statement.
#[derive(Debug, Clone)]
pub(crate) struct PreparedSqlStatement {
    /// The body with its `$N` placeholders still in place.
    pub(crate) body: spg_sql::ast::Statement,
    /// Declared parameter type names, in order; empty when PG would
    /// have inferred them.
    pub(crate) param_types: alloc::vec::Vec<String>,
    /// The whole `PREPARE …` text, which `pg_prepared_statements`
    /// reports verbatim.
    pub(crate) source: String,
}

/// `Clone` is O(1) on the catalog (Arc bump) and cheap typed-clones
/// on the trailers. Decouples "capture state" from "serialize bytes"
/// so the background-checkpoint worker can hold the snapshot and
/// produce bytes off the engine write lock.
#[derive(Debug, Clone)]
pub struct EngineSnapshot {
    catalog: Catalog,
    users: alloc::sync::Arc<UserStore>,
    publications: publications::Publications,
    subscriptions: subscriptions::Subscriptions,
    statistics: statistics::Statistics,
}

impl EngineSnapshot {
    /// Same envelope rules as `Engine::snapshot()`: bare catalog when
    /// every trailer is empty, full envelope otherwise.
    pub fn serialize(&self) -> Vec<u8> {
        if self.users.is_empty()
            && self.publications.is_empty()
            && self.subscriptions.is_empty()
            && self.statistics.is_empty()
        {
            self.catalog.serialize()
        } else {
            build_envelope(
                &self.catalog.serialize(),
                &users::serialize_users(&self.users),
                &self.publications.serialize(),
                &self.subscriptions.serialize(),
                &self.statistics.serialize(),
            )
        }
    }
}

/// v7.39 (parallel-agg P0) — host-injected parallel executor. The
/// engine is `no_std` and cannot spawn threads; like `ClockFn` /
/// `RandomFn`, the std-side host (spg-server / embedded-tokio)
/// injects an implementation at startup. `None` (the default, and
/// the only option in pure-`no_std` embeddings) keeps every code
/// path single-threaded and byte-identical to pre-P0 behaviour.
///
/// The callback returns `Box<dyn Any + Send>` so one trait serves
/// any shard-result type; call sites downcast what they produced.
pub trait ParallelRunner: Send + Sync {
    /// Run `f(0) .. f(n-1)`, possibly concurrently; return the
    /// results in shard order. Every call completes before return.
    fn run_shards(
        &self,
        n: usize,
        f: &(dyn Fn(usize) -> alloc::boxed::Box<dyn core::any::Any + Send> + Sync),
    ) -> alloc::vec::Vec<alloc::boxed::Box<dyn core::any::Any + Send>>;
}

/// Engine slot for the injected runner — a newtype so the `Engine`
/// derive(Debug) keeps working over the non-Debug trait object.
#[derive(Clone, Default)]
pub struct ParallelRunnerSlot(pub(crate) Option<alloc::sync::Arc<dyn ParallelRunner>>);

impl core::fmt::Debug for ParallelRunnerSlot {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(if self.0.is_some() {
            "ParallelRunner(<injected>)"
        } else {
            "ParallelRunner(none)"
        })
    }
}

/// v7.39 (parallel-agg P0) — below this many input rows a query
/// never parallelises: thread spin-up beats the win on small scans.
pub(crate) const PARALLEL_MIN_ROWS: usize = 100_000;

/// v7.39 — diagnostic counter: how many aggregate scans took the
/// sharded path (read by benches to ground-truth activation).
/// v7.39 (round 740) — matview delta ground-truth counters (the r735
/// lesson: a green content pin cannot distinguish "delta applied" from
/// "silently fell back to full"; these can).
pub static MATVIEW_FANOUT_BUFFERED: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(0);
pub static MATVIEW_DELTA_APPLIED: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(0);
pub static MATVIEW_DELTA_BAILED: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(0);
pub static PARALLEL_AGG_FIRED: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(0);

/// 9.0.5 — what PostgreSQL 18's `pg_stat_user_tables` reports about
/// maintenance, per table.
///
/// Engine-side and non-transactional, like the DML counters beside it:
/// these describe what the server did, not what a transaction did, and
/// a rolled-back transaction's ANALYZE still happened.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct MaintenanceStats {
    pub(crate) vacuum_count: u64,
    pub(crate) autovacuum_count: u64,
    pub(crate) analyze_count: u64,
    pub(crate) autoanalyze_count: u64,
    /// Milliseconds are what PostgreSQL reports; microseconds are what
    /// is measured, and the view divides.
    pub(crate) total_vacuum_us: u64,
    pub(crate) total_autovacuum_us: u64,
    pub(crate) total_analyze_us: u64,
    pub(crate) total_autoanalyze_us: u64,
    /// An operator's VACUUM; the daemon's stamp lives on the table.
    pub(crate) last_vacuum_us: Option<i64>,
    pub(crate) mod_since_analyze: u64,
    pub(crate) ins_since_vacuum: u64,
}

// The engine carries several independent session/capture flags (dialect,
// FK-checks, meta-view materialisation, redo capture); they're orthogonal
// switches, not a state enum begging to be modelled.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Default)]
pub struct Engine {
    /// v7.39 (parallel-agg P0) — see [`ParallelRunner`].
    pub(crate) parallel_runner: ParallelRunnerSlot,
    /// 9.2.0 — the committed database every connection reads: the base
    /// catalog, its version bookkeeping, roles, publications, statistics.
    /// See [`crate::world`].
    pub(crate) world: crate::world::WorldRef,
    /// Active TX slots, keyed by `TxId`. Empty when no TX is in flight.
    /// v4.41.1 runtime invariant: at most one entry (single-writer
    /// model unchanged). v4.42 will let dispatch hold multiple entries
    /// concurrently for group commit + engine MVCC.
    tx_catalogs: BTreeMap<TxId, TxState>,
    /// Which slot the next exec_* call should mutate. Set by
    /// `execute_in(sql, tx_id)` at the entry point; legacy `execute(sql)`
    /// sets it to `IMPLICIT_TX`. None when no TX is in flight (read /
    /// write goes straight against `catalog`).
    current_tx: Option<TxId>,
    /// 9.2.0 — the state every connection's engine handle shares:
    /// row locks, advisory locks, notifications, statistics. See
    /// [`crate::shared::Shared`].
    pub(crate) shared: alloc::sync::Arc<crate::shared::Shared>,
    /// v7.37.15 (Phase C.3) — kill switch for the in-place MVCC write
    /// path. `false` (default) = legacy physical semantics (DELETE
    /// physically removes the row, UPDATE replaces in place). `true` =
    /// the C.3 write path (DELETE tombstones via `mark_row_deleted`,
    /// UPDATE tombstones the old version + appends the new one, both
    /// keeping dead versions physically present for the now-uniformly-
    /// gated readers until vacuum reclaims them). `no_std` engine can't
    /// read env; the host (spg-server / spg-embedded) reads
    /// `SPG_MVCC_INPLACE` and calls [`Self::set_mvcc_inplace`]. Off
    /// until the write path + PG18 differential tests are proven.
    mvcc_inplace: bool,
    /// v7.37.16 — threshold-triggered synchronous vacuum at DML statement
    /// exit (autovacuum-lite).
    /// Default ON; hosts may disable via `SPG_AUTOVACUUM=0`.
    autovacuum: bool,
    /// v7.39 (round 173) — whether the statement-exit trigger runs the
    /// vacuum **inline**. Default ON (embedded: single-threaded host,
    /// the statement path is the only place work can happen). A host
    /// with a background autovacuum worker (spg-server) flips this off
    /// and drives [`Self::autovacuum_tick`] from its own thread instead
    /// — PG's shape, where autovacuum never runs inside a client
    /// statement. Only meaningful while `autovacuum` itself is on.
    autovacuum_inline: bool,
    /// v7.37.15 (Phase C) — TxId → writer version registry. When
    /// `exec_begin` opens an explicit transaction it allocates a
    /// fresh writer version (via [`Self::begin_writer_version`])
    /// and stashes the mapping here so the matching `exec_commit`
    /// / `exec_rollback` can call
    /// [`Self::commit_writer_version`] on the right entry. Empty
    /// when no explicit transactions are open.
    /// v7.39 (round 295, E3 Phase 1b) — rows a `SKIP LOCKED` pass found
    /// held by another transaction. Set by the locking pre-pass and
    /// consulted by the base scan, which is READ-only here: the locks
    /// themselves were taken under `&mut self` in the pre-pass, so the
    /// `&self` scan never mutates the lock table. (A `RefCell` there
    /// would cost `Engine: Sync`, which the server's `RwLock<Engine>`
    /// needs — see the RFC's §5.6.)
    pub(crate) lock_skip_rows: alloc::vec::Vec<(String, alloc::collections::BTreeSet<usize>)>,
    /// 9.2.0 — catalogs a write section replaced (a transaction's old
    /// shadow at its commit-time rebase, the committed catalog its COMMIT
    /// installs over), dropped once the section has let the database go.
    /// Dropping them was 14.7% of a COMMIT's time inside the section.
    pub(crate) section_garbage: Vec<Catalog>,
    /// 9.2.0 — the writer versions under which statements outside a
    /// transaction claimed referenced keys ([`crate::fk_claims`]), held
    /// until their rows are published.
    pub(crate) statement_fk_claims: Vec<u64>,
    /// 9.2.0 — the `spg_stat_query` key of each statement text this
    /// handle ran lately. A prepared statement's text was normalised again
    /// on every execution, inside the lock every connection records
    /// under: 3% of sentori's ingest transaction.
    pub(crate) stat_keys: crate::lru_map::LruMap<alloc::sync::Arc<str>>,
    /// 9.2.0 — this statement is waiting for a table lock: it keeps its
    /// place in the queue for its next try ([`crate::table_locks`]).
    pub(crate) rel_lock_waiting: core::sync::atomic::AtomicBool,
    /// 9.2.0 — the rows this statement's first run matched, kept while it
    /// waits and runs again ([`crate::epq`]).
    pub(crate) epq: hashbrown::HashMap<crate::epq::EpqOwner, crate::epq::EpqRows>,
    /// 9.2.0 — for the engine a catalog query runs in: the server's shared
    /// state it was made from, which its lock observers read
    /// ([`crate::lock_waits`]).
    pub(crate) observed: Option<alloc::sync::Arc<crate::shared::Shared>>,
    /// 9.2.0 — the statement just run was a COMMIT that an aborted
    /// transaction turned into a ROLLBACK; see
    /// [`Engine::statement_ran_as_rollback`].
    ran_as_rollback: bool,
    tx_writer_versions: BTreeMap<TxId, u64>,
    /// v7.37.15 (Epic W slice 2) — the current statement's autocommit
    /// writer version, memoized. In autocommit
    /// [`Self::writer_version_for_current_stmt`] mints a fresh version
    /// via `next_version()` (a `fetch_add`), so calling it a second
    /// time — e.g. when the redo drain post-stamps `RowChange`s —
    /// would allocate a *different* number than the writes actually
    /// used. Memoizing the first allocation for the duration of one
    /// statement makes the drain stamp read back the exact version the
    /// rows were written with, without advancing the counter twice.
    /// `None` outside a statement / before the first fetch; saved and
    /// reset per `execute_in_with_cancel` so it never leaks across
    /// statements. Explicit transactions bypass this (their version is
    /// the deterministic `tx_writer_versions` entry).
    stmt_writer_version: Option<u64>,

    /// 9.2.0 — the default session (id 0): an embedded host's only one,
    /// and the one a thread uses when it acts for no session this engine
    /// knows.
    session0: SessionBag,
    /// 9.2.0 — every other session's state. A thread acting for a session
    /// reads and writes its entry through `sess()` / `sess_mut()`; which
    /// entry is recorded per THREAD (see `session_scope`), not here, so
    /// two connections never share one. A slot is emptied when its
    /// session ends and reused by the next.
    sessions: Vec<Option<SessionEntry>>,
    /// Session id → its slot in `sessions`.
    session_slots: BTreeMap<u32, usize>,
    /// Capacity a session's plan cache is created with; changed for all of
    /// them by `set_plan_cache_max`.
    plan_cache_max: usize,
    /// Optional wall clock used to satisfy `NOW()` / `CURRENT_TIMESTAMP`
    /// / `CURRENT_DATE`. Set by the host environment.
    clock: Option<ClockFn>,
    /// v7.40.12 — microseconds this statement's `pg_sleep` calls asked
    /// for. The engine does NOT sleep: it holds the shared engine lock,
    /// so sleeping here would stall every writer for the duration, and
    /// PG's `pg_sleep` stalls nobody. The pre-pass records the request
    /// and the HOST sleeps after the guard drops. Cleared at the start
    /// of every statement so an undrained request cannot leak into the
    /// next one.
    pending_sleep_us: u64,
    /// v4.1 cryptographic RNG for per-user password salt. Set by the
    /// host. `None` means SQL-driven `CREATE USER` uses a
    /// deterministic fallback — see `SaltFn`.
    salt_fn: Option<SaltFn>,
    /// v4.2 per-query row cap. `None` = unlimited. When set, a
    /// SELECT that materialises more than `n` rows returns
    /// `EngineError::RowLimitExceeded`. Enforced before the result
    /// is shaped into wire frames so a runaway scan can't blow the
    /// server's heap.
    max_query_rows: Option<usize>,
    /// v7.30.3 (mailrs round-26) per-query byte cap on join/filter
    /// materialisation. `None` = unlimited. Approximate net
    /// accounting (Value heap payloads + per-cell enum overhead)
    /// charged at every point the join pipeline clones rows;
    /// crossing the cap raises `EngineError::QueryBytesExceeded`
    /// instead of pressuring the host into reclaim livelock. The
    /// host wires this to `SPG_MAX_QUERY_BYTES` (embed defaults it
    /// ON; the server keeps its allocator-precise budget as the
    /// outer layer).
    pub(crate) max_query_bytes: Option<usize>,
    /// v7.39 (round 786, T35 Phase A) — host factory for spill runs.
    /// `None` (the default, and every embedded caller that has not opted
    /// in) keeps today's behaviour exactly: a sort that outgrows
    /// `max_query_bytes` still refuses rather than spilling.
    pub(crate) temp_run_factory: Option<crate::TempRunFactory>,
    /// v6.5.2 — connection-state provider callback. spg-server
    /// registers a function at startup that snapshots its
    /// per-pgwire-connection registry into `ActivityRow`s; engine
    /// reads through it on every `SELECT * FROM spg_stat_activity`.
    /// `None` ⇒ no-data (returns empty rows; matches the no_std
    /// embedded callers that don't run pgwire).
    activity_provider: Option<ActivityProvider>,
    /// v6.5.3 — audit-chain provider + verifier. Same pattern as
    /// activity_provider: spg-server registers both at startup;
    /// engine reads through on `SELECT * FROM spg_audit_chain` and
    /// `SELECT * FROM spg_audit_verify`. `None` ⇒ no-data.
    audit_chain_provider: Option<AuditChainProvider>,
    audit_verifier: Option<AuditVerifier>,
    /// v6.5.6 — slow-query log threshold in microseconds. When set,
    /// every successful execute whose elapsed exceeds the threshold
    /// gets fed to the registered slow-query log callback (so
    /// spg-server can emit a structured log line). Default `None`
    /// = no slow-query logging.
    slow_query_threshold_us: Option<u64>,
    slow_query_logger: Option<SlowQueryLogger>,
    /// v7.40.11 — what THIS statement put in an AUTO_INCREMENT column,
    /// which is a different quantity from `LAST_INSERT_ID()` and is the
    /// one the MySQL wire's OK packet carries. Measured on MySQL 9.7.2
    /// through a driver reading the packet: an insert that generated a
    /// key reports it, an insert that supplied an EXPLICIT key reports
    /// that (while `LAST_INSERT_ID()` is left alone by it), and an
    /// UPDATE or DELETE reports 0 — where `LAST_INSERT_ID()` still holds
    /// the earlier insert's value.
    ///
    /// Reset by the statement driver before every statement, so a stale
    /// value can never be reported as a key this statement made: JDBC
    /// turns this field into `getGeneratedKeys()`, and a wrong key there
    /// is worse than none.
    pub(crate) statement_insert_id: core::sync::atomic::AtomicI64,
    /// v7.39 (pg_stat knife A) — host-injected live backend count for
    /// pg_stat_database.numbackends (ClockFn-style fn slot; the server
    /// wires its connection registry, embedded stays None -> 1).
    pub(crate) backend_count_fn: Option<BackendCountFn>,
    /// v7.39 (tz epic) — injected IANA timezone lookups; None on a
    /// host without zoneinfo (named zones then fail to SET, honestly).
    pub(crate) tz_offset_fn: Option<TzOffsetFn>,
    pub(crate) tz_localize_fn: Option<TzLocalizeFn>,
    pub(crate) tz_canon_fn: Option<TzCanonFn>,
    pub(crate) tz_abbrev_fn: Option<TzAbbrevFn>,
    /// v7.39 (round 502) — see [`TzAllFn`].
    pub(crate) tz_all_fn: Option<TzAllFn>,
    /// v7.38 (read01 P3.19) — what each transaction has done to its
    /// session's settings, PER TRANSACTION SLOT: the settings before its
    /// first change (ROLLBACK), the ones its plain `SET`s leave (COMMIT),
    /// and one pair per open savepoint (`ROLLBACK TO`). See
    /// `transaction::TxGucs`; until 9.2.0 this was an undo log of `SET
    /// LOCAL` alone, and a plain `SET` survived a ROLLBACK.
    ///
    /// v7.39 — this was one `Vec` for the whole Engine while the values
    /// it restores live in the per-connection `SessionBag`, so a server
    /// with two connections replayed one connection's undo log into
    /// another's session: measured, connection A committed a
    /// transaction of its own and came out holding `app.k = 'Bvalue'`,
    /// a value only connection B had ever written. Keyed by `TxId` now,
    /// like `tx_writer_versions` — per-slot state that must outlive the
    /// removal of the slot's `TxState`, which every COMMIT path does
    /// before it reverts these.
    pub(crate) tx_gucs: BTreeMap<TxId, crate::transaction::TxGucs>,
    /// v7.12.7 — depth counter for trigger-emitted embedded SQL.
    /// Each time the engine executes a `DeferredEmbeddedStmt` it
    /// increments this; the recursive `execute_stmt_with_cancel`
    /// inside that path checks against [`MAX_TRIGGER_RECURSION`]
    /// to bound runaway cascades (trigger A's UPDATE on table B
    /// fires trigger B which UPDATEs table A which fires trigger
    /// A again…). Reset to 0 once the original DML returns.
    trigger_recursion_depth: u32,
    /// v7.39 (round 140) — set while a DELETE / UPDATE is being re-run by the
    /// DO ALSO rule wrapper so the wrapper's inner call does not re-enter the
    /// rule-rewrite path (which would recurse forever). INSERT captures its
    /// post-image rows directly and needs no such guard.
    rule_rewrite_active: bool,
    /// v7.38 元机制 D — frozen snapshot of `SPG_TEST_*` env vars. Read
    /// once at construction (`with_env_cfg`) and queried on hot paths
    /// via `engine.env_cfg().<field>`. Production builds keep this at
    /// `EnvConfig::default()`, so the optimiser can const-fold every
    /// `if env_cfg.<field>` gate. See `testkit::env_config` + the
    /// `xtests/sigil/test-mode-gucs.md` index.
    env_cfg: testkit::EnvConfig,
    /// v7.38 P0 元机制 A — per-engine `injection_points` attach
    /// table. Only exists when the crate is built with the
    /// `injection-points` feature; release builds carry no field.
    /// Pushed onto the thread-local stack by
    /// `enter_injection_scope()` so the `injection_point!()` macro
    /// can find it from anywhere in the executor without rewiring
    /// every signature. See
    /// `crates/spg-engine/src/testkit/injection.rs`.
    #[cfg(feature = "injection-points")]
    injection_store: alloc::sync::Arc<crate::testkit::injection::InjectionStore>,
    /// v7.34 (crash-recovery P0 #2) — row-level redo capture. When the
    /// embedding layer turns this on (persistence enabled), each mutating
    /// `execute` records the physical [`RowChange`]s it applied; the
    /// engine drains them into `last_redo` on success, and the embedded
    /// layer reads them via [`Engine::take_redo`] to write the WAL in
    /// place of the SQL text. Off (default) = zero capture overhead.
    redo_capture: bool,
    /// 9.2.0 (S1) — what the last COMMIT of a row-redo transaction
    /// committed, for the host to log (`take_committed_row_changes`).
    committed_row_changes: Option<alloc::vec::Vec<spg_storage::keyed_redo::TableChanges>>,
    /// 9.2.0 (S1) — the rows a row-redo transaction had written when it
    /// left row-redo mode, for the host to log ahead of the statement that
    /// made it leave (`take_row_redo_handover`).
    row_redo_handover: Option<alloc::vec::Vec<spg_storage::keyed_redo::TableChanges>>,
    /// 9.2.0 (S2) — the host asked for the next statement's rows
    /// (`request_row_redo`); taken when it starts.
    row_redo_requested: bool,
    /// 9.2.0 (N4c) — the host asked that the next statement, if it is an
    /// in-place transaction's COMMIT, stop before ending the transaction
    /// (`request_split_commit`); taken when it starts, into
    /// `commit_may_split` for its run.
    split_commit_requested: bool,
    commit_may_split: bool,
    /// 9.2.0 (N4c) — a COMMIT that ran next to readers and stopped before
    /// ending its transaction, for the host to finish once it has logged
    /// the rows (`finish_prepared_commit`).
    prepared_commit: Option<TxId>,
    /// 9.2.0 (N1) — how to take back the last autocommit write if its
    /// log record cannot be written or made durable
    /// (`take_statement_undo`).
    statement_undo: Option<StatementUndo>,
    /// 9.2.0 (N3) — a statement parsed by `row_section_targets`, reused by
    /// the run of the same text.
    preparsed: Option<(String, spg_sql::ast::Statement)>,
    /// 9.2.0 (N3) — the tables a row section that holds the world alone
    /// may write (`Engine::begin_rows`).
    alone_rows: Option<alloc::vec::Vec<String>>,
    /// Redo captured by the most recent successful mutating `execute`,
    /// awaiting drain by the embedding layer. Cleared on each capture.
    last_redo: Vec<RowChange>,
}

/// v7.12.7 — hard cap on nested trigger-emitted embedded SQL
/// fires. 16 deep is well past anything a normal trigger graph
/// uses while still preventing infinite-loop wedging.
const MAX_TRIGGER_RECURSION: u32 = 16;

/// v6.5.6 — callback signature for slow-query log emission. Called
/// with `(sql, elapsed_us)` once per successful execute that crosses
/// the threshold.
pub type SlowQueryLogger = fn(&str, u64);

/// v6.5.2 — one row of `spg_stat_activity`. Engine-public so
/// spg-server can construct rows without re-exporting internal
/// dispatch types.
#[derive(Debug, Clone)]
pub struct ActivityRow {
    pub pid: u32,
    pub user: String,
    /// v7.39 (round 319, V52) — the peer's IP, empty when the connection
    /// has no TCP peer (PG reports NULL there).
    pub client_addr: String,
    /// v7.39 (round 319, V52) — the peer's port. PG reports **-1**, not
    /// NULL, for a connection with no TCP port; measured on PG 18.4.
    pub client_port: i32,
    /// v7.39 (round 319, V52) — the database this connection named. Empty
    /// when it named none; both `pg_stat_activity.datname` and
    /// `SHOW PROCESSLIST.db` report that as NULL.
    pub database: String,
    pub started_at_us: i64,
    pub current_sql: String,
    /// v7.37.14 (B6.3) — PG-style wait-event categorisation
    /// ("Lock", "LWLock", "IPC", "IO", "Timeout", "Client",
    /// "BufferPin", "Extension", ""). Empty string means idle.
    /// Pair with `wait_event` to identify "what specifically is
    /// the backend waiting on" the same way PG does.
    pub wait_event_type: String,
    pub wait_event: String,
    pub elapsed_us: i64,
    /// 9.0.4 — the connection's transaction slot, so the engine can
    /// answer `state` and `xact_start` from the transaction ITSELF.
    ///
    /// `in_transaction` below is a flag the host keeps, and on the
    /// PostgreSQL wire nothing ever wrote it: every connection read
    /// `idle` however long it had been sitting in an open transaction,
    /// and `xact_start` was NULL for all of them. `idle in transaction`
    /// is the state an operator goes looking for.
    ///
    /// `None` for a background process, which has no slot.
    pub tx_id: Option<TxId>,
    pub in_transaction: bool,
    /// v7.17 Phase 2.4 — startup-param `application_name` (or the
    /// last value the client sent via `SET application_name = '...'`).
    /// Empty when the client never declared one.
    pub application_name: String,
    /// v7.39 (round 474) — PG's `backend_type`: `client backend` for a
    /// connection, or the worker's own name for a background process.
    ///
    /// pg_stat_activity used to hardcode `client backend`, so SPG's own
    /// background workers — the ones that hold the engine write lock and
    /// are exactly what an operator is looking for when a statement
    /// stalls — did not appear at all. PG18 lists eight of them beside
    /// the single client backend on an idle server.
    pub backend_type: String,
}

impl ActivityRow {
    /// The `backend_type` PG gives a background process: no database, no
    /// user, no query, and a state PG reports as NULL.
    #[must_use]
    pub fn background(pid: u32, backend_type: &str) -> Self {
        Self {
            pid,
            user: String::new(),
            client_addr: String::new(),
            client_port: -1,
            database: String::new(),
            started_at_us: 0,
            current_sql: String::new(),
            wait_event_type: String::new(),
            wait_event: String::new(),
            elapsed_us: 0,
            tx_id: None,
            in_transaction: false,
            application_name: String::new(),
            backend_type: backend_type.into(),
        }
    }
}

/// v6.5.2 — provider callback type. Fresh snapshot returned each
/// call; engine doesn't cache the slice.
pub type ActivityProvider = fn() -> Vec<ActivityRow>;

/// v7.39 (round 318, V41) — how loud a diagnostic the statement raised is.
/// PG distinguishes them on the wire (`S`/`V` fields of NoticeResponse) and
/// clients act on it: psql prints `WARNING:` in a different colour, and
/// several drivers surface warnings to the application while dropping
/// notices. Emitting everything as NOTICE loses that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NoticeSeverity {
    Notice,
    Warning,
    /// v7.39 (round 757, F31-B3) — `RAISE INFO`. PG sends INFO to the
    /// client ALWAYS, regardless of `client_min_messages`.
    Info,
}

impl NoticeSeverity {
    /// The non-localized severity string PG puts in the `V` field.
    #[must_use]
    pub const fn as_pg_str(self) -> &'static str {
        match self {
            Self::Notice => "NOTICE",
            Self::Warning => "WARNING",
            Self::Info => "INFO",
        }
    }
}

/// v7.39 (round 318, V41) — one diagnostic the statement raised, in PG's
/// exact wording minus the severity banner (the wire layer adds that).
#[derive(Debug, Clone)]
pub struct Notice {
    pub severity: NoticeSeverity,
    pub message: String,
}

/// v6.5.3 — one row of `spg_audit_chain`. Engine-public so
/// spg-server can construct rows directly from `AuditEntry`.
#[derive(Debug, Clone)]
pub struct AuditRow {
    pub seq: i64,
    pub ts_ms: i64,
    pub prev_hash_hex: String,
    pub entry_hash_hex: String,
    pub sql: String,
}

/// v6.5.3 — chain-table provider + verifier. spg-server registers
/// fn pointers that snapshot / verify the audit log. `verify`
/// returns `(verified_count, broken_at_seq)` — `broken_at_seq` is
/// `-1` on a clean chain.
pub type AuditChainProvider = fn() -> Vec<AuditRow>;
pub type AuditVerifier = fn() -> (i64, i64);

impl Engine {
    pub fn new() -> Self {
        Self {
            world: crate::world::WorldRef::Owned(crate::world::World {
                catalog: Self::shared(Catalog::new()),
                users: alloc::sync::Arc::new(UserStore::new()),
                publications: publications::Publications::new(),
                subscriptions: subscriptions::Subscriptions::new(),
                statistics: statistics::Statistics::new(),
                commit_epoch: 0,
                meta_views_materialised: false,
                matview_refresh_watermark: alloc::collections::BTreeMap::new(),
                matview_maintainable: alloc::collections::BTreeMap::new(),
                matview_delta_buf: alloc::collections::BTreeMap::new(),
                matview_delta_overflow: alloc::collections::BTreeSet::new(),
                matview_row_map: alloc::collections::BTreeMap::new(),
            }),
            parallel_runner: ParallelRunnerSlot::default(),
            tx_catalogs: BTreeMap::new(),
            current_tx: None,
            session0: SessionBag::default(),
            sessions: Vec::new(),
            session_slots: BTreeMap::new(),
            plan_cache_max: plan_cache::PLAN_CACHE_MAX_ENTRIES,
            shared: alloc::sync::Arc::new(crate::shared::Shared::new()),
            mvcc_inplace: !cfg!(feature = "mvcc-inplace-off"),
            autovacuum: true,
            autovacuum_inline: true,
            lock_skip_rows: alloc::vec::Vec::new(),
            section_garbage: Vec::new(),
            statement_fk_claims: Vec::new(),
            stat_keys: crate::lru_map::LruMap::default(),
            rel_lock_waiting: core::sync::atomic::AtomicBool::new(false),
            epq: hashbrown::HashMap::new(),
            observed: None,
            ran_as_rollback: false,
            tx_writer_versions: BTreeMap::new(),
            stmt_writer_version: None,
            clock: None,
            pending_sleep_us: 0,
            salt_fn: None,
            max_query_rows: None,
            max_query_bytes: None,
            temp_run_factory: None,
            activity_provider: None,
            audit_chain_provider: None,
            audit_verifier: None,
            slow_query_threshold_us: None,
            slow_query_logger: None,
            statement_insert_id: core::sync::atomic::AtomicI64::new(0),
            backend_count_fn: None,
            tz_offset_fn: None,
            tz_localize_fn: None,
            tz_canon_fn: None,
            tz_abbrev_fn: None,
            tz_all_fn: None,
            tx_gucs: BTreeMap::new(),
            trigger_recursion_depth: 0,
            rule_rewrite_active: false,
            env_cfg: testkit::EnvConfig::default(),
            #[cfg(feature = "injection-points")]
            injection_store: alloc::sync::Arc::new(
                crate::testkit::injection::InjectionStore::default(),
            ),
            redo_capture: false,
            committed_row_changes: None,
            row_redo_handover: None,
            row_redo_requested: false,
            split_commit_requested: false,
            commit_may_split: false,
            prepared_commit: None,
            statement_undo: None,
            preparsed: None,
            alone_rows: None,
            last_redo: Vec::new(),
        }
    }

    /// v7.11.0 — clone the engine's committed catalog + read-time
    /// state into a frozen `CatalogSnapshot`. Cheap (`Catalog` is
    /// backed by `PersistentVec`; cloning is O(log n) per table).
    /// Subsequent writes to this engine are invisible to the
    /// snapshot; the snapshot is self-contained and can be moved
    /// to another thread for concurrent `execute_readonly_on_snapshot`
    /// calls. The basis for [`AsyncReadHandle`] in spg-embedded-tokio
    /// and any other read-fanout pattern.
    #[must_use]
    pub fn clone_snapshot(&self) -> CatalogSnapshot {
        CatalogSnapshot {
            catalog: self.active_catalog().clone(),
            statistics: self.world.statistics.clone(),
            clock: self.clock,
            max_query_rows: self.max_query_rows,
        }
    }

    /// v7.39 (round 513) — does this role exist? `'x'::regrole` needs it,
    /// and roles live on the engine rather than the catalog.
    #[must_use]
    pub fn role_exists(&self, name: &str) -> bool {
        // v7.39 (round 696) — the SESSION's own identity, same class as the
        // `postgres` case below and missed by it. `current_user` reported
        // the connected name while this predicate denied it, so `SET ROLE
        // <me>` refused the role the session was already running as.
        if name == self.session_user() {
            return true;
        }
        // The engine's default identity exists even before any CREATE USER.
        //
        // v7.39 (round 652) — and so does `postgres`. `synth_pg_roles`
        // has always inserted it as the bootstrap superuser when no user
        // by that name was created, so this predicate and the catalogue
        // it is supposed to reflect disagreed: `pg_roles` listed
        // `postgres` while `'postgres'::regrole` said it did not exist.
        // Every pg_dump names it (`OWNER TO postgres`), so the ALTER
        // TABLE OWNER check added this round would have refused the one
        // role that appears in essentially every dump.
        self.effective_users().contains(name)
            || name.eq_ignore_ascii_case("admin")
            || name.eq_ignore_ascii_case("postgres")
            // 7.38.1 S5.2 — PG's predefined pg_* roles exist without
            // anyone creating them, and pg_dump's ACL section GRANTs
            // to `pg_database_owner` on every dump of `public`.
            || matches!(
                name.to_ascii_lowercase().as_str(),
                "pg_database_owner"
                    | "pg_read_all_data"
                    | "pg_write_all_data"
                    | "pg_monitor"
                    | "pg_read_all_settings"
                    | "pg_read_all_stats"
                    | "pg_stat_scan_tables"
                    | "pg_signal_backend"
                    | "pg_checkpoint"
                    | "pg_maintain"
                    | "pg_use_reserved_connections"
                    | "pg_create_subscription"
            )
    }

    /// v7.39 (round 520) — the role an oid names, as `pg_get_userbyid`
    /// reports it.
    #[must_use]
    pub fn role_name_for_oid(&self, oid: i64) -> Option<String> {
        // 8.0.3 — the numbering `pg_roles` publishes, so a join on
        // `relowner = pg_roles.oid` and `pg_get_userbyid(relowner)` name the
        // same role.
        crate::role_directory::RoleDirectory::of(self)
            .name_of(oid)
            .map(String::from)
    }

    /// v7.37.15 (Phase B / C / E) — current per-row visibility
    /// snapshot for in-engine scans. Captures the live writer-
    /// version cursor + active-writer set; readers built from this
    /// Snapshot see committed state through the moment of capture
    /// and DO NOT observe uncommitted writes still inside
    /// `active_writer_versions`.
    ///
    /// Phase E: if there's an explicit transaction in flight under
    /// REPEATABLE READ or SERIALIZABLE isolation, returns the
    /// snapshot the tx cached at BEGIN time — every statement in
    /// the tx sees the same coherent prior-committed view. READ
    /// COMMITTED (the default) returns a fresh snapshot per call,
    /// matching PG's per-statement visibility semantics.
    ///
    /// `oldest_active = version` when no writer is in flight (== no
    /// dead row could still be observed); else == min of active
    /// versions (vacuum-floor).
    #[must_use]
    pub fn current_snapshot(&self) -> spg_storage::snapshot::Snapshot {
        // v7.39 (round 297, E3 Phase 1b) — carry the SKIP LOCKED
        // exclusions on the snapshot. Every row source threads a
        // snapshot through `is_row_visible`, so this is the one place
        // that cannot be routed around; adding the filter per scan site
        // missed the live path three times.
        let cat = self.active_catalog();
        let rows = |(t, set): &(String, _)| Some((cat.get(t)?.rel_id(), Clone::clone(set)));
        let locked_out = self.lock_skip_rows.iter().filter_map(rows).collect();
        let mut snap = self.current_snapshot_inner();
        snap.locked_out = locked_out;
        snap
    }

    fn current_snapshot_inner(&self) -> spg_storage::snapshot::Snapshot {
        // Phase E — if we're inside a RR/SER tx, return its
        // cached snapshot so the whole tx sees one frozen view.
        if let Some(tx_id) = self.current_tx
            && let Some(state) = self.tx_catalogs.get(&tx_id)
            && let Some(s) = state.cached_snapshot.as_ref()
        {
            let mut s = s.clone();
            s.own_also = self.own_savepoint_versions();
            return s;
        }
        // v7.37.15 (Phase C.3, step 1) — carry the current tx's writer
        // version as the snapshot's `tx_id` so the visibility gate's
        // self-write branch (`visible` step 1) recognises rows this
        // transaction stamped (`xmin == v`, with `v` in
        // `active_writer_versions`). Without this the tx's own
        // uncommitted rows fall to the in-progress step and become
        // invisible to itself on the gated read paths. Autocommit reads
        // (no `tx_writer_versions` entry) keep `tx_id = 0`.
        let reader_tx_id = self
            .current_tx
            .and_then(|t| self.tx_writer_versions.get(&t).copied())
            .unwrap_or(0);
        let version = spg_storage::row_header::current_version();
        let versions = self.shared.tx_versions.lock();
        if versions.active.is_empty() {
            // Hot path: no writer in flight. Snapshot::unbounded()
            // would also work, but pinning to the live cursor
            // means the snapshot's oldest_active is accurate
            // (= version) so subsequent vacuum can advance.
            return spg_storage::snapshot::Snapshot::new(
                version,
                spg_storage::snapshot::InProgressSet::empty(),
                version,
                reader_tx_id,
            );
        }
        let sorted: alloc::vec::Vec<u64> = versions.active.keys().copied().collect();
        drop(versions);
        let oldest = *sorted.first().unwrap_or(&version);
        let mut snap = spg_storage::snapshot::Snapshot::new(
            version,
            spg_storage::snapshot::InProgressSet::from_sorted(sorted),
            oldest,
            reader_tx_id,
        );
        snap.own_also = self.own_savepoint_versions();
        snap
    }

    /// 9.2.0 (N4) — the writer versions of the calling thread's
    /// transaction's open savepoints, sorted: rows they stamped are the
    /// transaction's own.
    pub(crate) fn own_savepoint_versions(&self) -> spg_storage::snapshot::InProgressSet {
        let mut subs: alloc::vec::Vec<u64> = self
            .current_tx
            .and_then(|t| self.tx_catalogs.get(&t))
            .map(|st| st.place_savepoints.iter().map(|(_, v)| *v).collect())
            .unwrap_or_default();
        subs.sort_unstable();
        subs.dedup();
        spg_storage::snapshot::InProgressSet::from_sorted(subs)
    }

    /// v7.37.15 (Phase C) — allocate the next writer version AND
    /// add it to the in-flight set so concurrent snapshots hide
    /// the resulting writes until [`Self::commit_writer_version`]
    /// removes the entry. Returns the allocated version so the
    /// writer can stamp it on `xmin` / `xmax`.
    pub fn begin_writer_version(&mut self) -> u64 {
        let v = spg_storage::row_header::next_version();
        let session = self.session_id();
        self.shared.tx_versions.lock().active.insert(v, session);
        v
    }

    /// v7.37.15 (Phase C) — mark a previously-allocated writer
    /// version as committed. Subsequent snapshots stop including
    /// it in `in_progress`, so the writes the version stamped
    /// become visible to new readers.
    ///
    /// No-op if the version was never allocated; matches PG's
    /// idempotent `TransactionIdCommitTree` semantics.
    pub fn commit_writer_version(&mut self, v: u64) {
        self.shared.tx_versions.lock().active.remove(&v);
    }

    /// v7.37.15 (Phase C.2) — mark a previously-allocated writer
    /// version as ABORTED (rolled back). Removes it from the in-flight
    /// set and records it in `aborted_versions` so the visibility
    /// oracle ([`Self::xact_status`]) reports `Aborted` rather than
    /// silently treating it as committed once it leaves the in-flight
    /// set. Phase C.3's in-place write path relies on this: a
    /// rolled-back version's xmin/xmax stamps stay physically present
    /// until vacuum reclaims them, and readers must NOT see them.
    ///
    /// Idempotent; a no-op if the version was never allocated.
    pub fn abort_writer_version(&mut self, v: u64) {
        let mut versions = self.shared.tx_versions.lock();
        versions.active.remove(&v);
        versions.aborted.insert(v);
    }

    /// v7.37.15 (Phase C.2) — the visibility oracle's terminal-status
    /// lookup for one version. In-flight if still allocated, Aborted
    /// if it rolled back, otherwise Committed (the default for a
    /// version that left the in-flight set the normal way, and for
    /// every frozen / pruned old version the engine no longer tracks).
    ///
    /// `aborted_versions` is bounded by pruning below `oldest_active`
    /// during vacuum (Phase D): once no live snapshot can still see an
    /// aborted version's stamps, its entry is dropped. Until Phase D
    /// lands the set only grows with rolled-back transactions — noted
    /// as a never-die follow-up, not a steady-state leak on the
    /// commit path.
    #[must_use]
    pub fn xact_status(&self, v: u64) -> spg_storage::snapshot::XactStatus {
        crate::eval::XactView::new(None, &self.shared.tx_versions).status(v)
    }

    /// v7.37.15 (Phase C.4) — acquire a tuple lock on a stable
    /// `(RelId, RowId)` for writer `version`. The in-place write path
    /// (C.3) calls this before stamping xmax; `SELECT ... FOR UPDATE`
    /// wires here via the parser's lock-strength clause (C.4). Returns
    /// the [`LockOutcome`](crate::locks::LockOutcome) the caller acts on
    /// (grant / park / skip / fail / deadlock-abort).
    pub fn acquire_row_lock(
        &mut self,
        rel: spg_storage::row_header::RelId,
        row: spg_storage::row_header::RowId,
        mode: crate::locks::LockMode,
        version: u64,
        policy: crate::locks::WaitPolicy,
    ) -> crate::locks::LockOutcome {
        let outcome = self
            .shared
            .locks
            .lock()
            .acquire(rel, row, mode, version, policy);
        match &outcome {
            crate::locks::LockOutcome::WouldBlock { on } => {
                self.note_locking_read_wait(on, Some((rel, row, mode)), version);
            }
            crate::locks::LockOutcome::Deadlock { victim } if *victim != version => {
                self.note_locking_read_wait(&[], Some((rel, row, mode)), version);
            }
            _ => {}
        }
        outcome
    }

    /// v7.37.15 (Phase C.4) — release every lock + wait held by
    /// `version` at transaction end, and (9.2.0) the unique keys it
    /// claimed. Called from `exec_commit` /
    /// `exec_rollback` alongside the writer-version bookkeeping.
    pub fn release_tx_locks(&mut self, version: u64) {
        self.shared.locks.lock().release_all(version);
        self.shared.unique_claims.lock().release(version);
        self.shared.fk_claims.lock().release(version);
    }

    /// 7.38.1 S2.1 — drop the tuple locks an AUTOCOMMIT statement took
    /// (its implicit transaction ends with it). A no-op inside an open
    /// transaction (those release at COMMIT/ROLLBACK) and when the
    /// statement allocated no writer version.
    pub(crate) fn release_autocommit_stmt_locks(&mut self) {
        let in_tx = self
            .current_tx
            .is_some_and(|tx| self.tx_writer_versions.contains_key(&tx));
        if in_tx {
            return;
        }
        // 9.2.0 — a statement that waits keeps what it holds until it ends
        // (see `lock_waits`).
        if self.statement_waits() {
            return;
        }
        if let Some(v) = self.stmt_writer_version {
            self.shared.locks.lock().release_all(v);
        }
        // 9.2.0 — and its table locks, unless it is waiting for one and
        // keeps its place for the next try.
        if !self
            .rel_lock_waiting
            .load(core::sync::atomic::Ordering::Relaxed)
        {
            self.release_session_table_locks();
        }
    }

    /// v7.37.15 (Phase C.4) — number of rows currently locked, for the
    /// `pg_locks` enumeration and tests.
    #[must_use]
    pub fn locked_row_count(&self) -> usize {
        self.shared.locks.lock().locked_row_count()
    }

    /// v7.37.15 (Phase C.3) — is the in-place MVCC write path enabled?
    /// `false` (default) keeps legacy physical DELETE/UPDATE. The C.3
    /// writers consult this to choose tombstone-vs-physical.
    #[must_use]
    pub fn mvcc_inplace(&self) -> bool {
        self.mvcc_inplace
    }

    /// v7.37.15 (Phase C.3) — enable/disable the in-place MVCC write
    /// path. Called by the host after reading `SPG_MVCC_INPLACE` (the
    /// `no_std` engine can't read the environment itself). Off until
    /// the write path is proven against PG18 differential tests.
    pub fn set_mvcc_inplace(&mut self, on: bool) {
        self.mvcc_inplace = on;
    }

    /// v7.39 (parallel-agg P0) — inject the host's parallel executor
    /// (see [`ParallelRunner`]). Called once at host startup; the
    /// engine stays single-threaded without it.
    /// v7.39 (pg_stat knife A) — inject the host's live backend count.
    pub fn set_backend_count_fn(&mut self, f: BackendCountFn) {
        self.backend_count_fn = Some(f);
    }

    /// v7.39 (read01 pgstatfuncs.c) — inject the host's calling-connection
    /// identity for pg_backend_pid().
    /// v7.39 (round 476) — register the WAL byte-position provider.
    /// 9.2.0 — for the process, not this handle (see `host`).
    pub fn set_wal_lsn_fn(&mut self, f: WalLsnFn) {
        crate::host::set_wal_lsn(f);
    }

    pub fn set_backend_pid_fn(&mut self, f: BackendPidFn) {
        crate::host::set_backend_pid(f);
    }

    /// v7.39 (round 318, V51) — inject the host's connection-control hook,
    /// so `pg_cancel_backend` / `pg_terminate_backend` / `KILL` act instead
    /// of answering a constant.
    pub fn set_backend_signal_fn(&mut self, f: BackendSignalFn) {
        crate::host::set_backend_signal(f);
    }

    /// v7.39 (round 786, T35 Phase A) — install the host's spill-run
    /// factory. Without one the engine cannot spill and a sort that
    /// outgrows `max_query_bytes` keeps refusing, which is exactly the
    /// behaviour every caller has today.
    pub fn set_temp_run_factory(&mut self, f: crate::TempRunFactory) {
        self.temp_run_factory = Some(f);
    }

    /// Whether spilling is available in this process.
    #[must_use]
    pub fn can_spill(&self) -> bool {
        self.temp_run_factory.is_some()
    }

    /// v7.39 (round 786) — open a fresh spill run, or `None` when no
    /// host factory is installed. Phase B's run generation calls this;
    /// it lives here so the `None` path stays a single decision point.
    pub(crate) fn open_temp_run(
        &self,
    ) -> Option<Result<alloc::boxed::Box<dyn crate::TempRun>, crate::TempStoreError>> {
        self.temp_run_factory.map(|f| f())
    }

    /// v7.39 (tz epic) — inject the host's IANA timezone lookups
    /// (spg-tzif's fn family on std hosts).
    pub fn set_tz_fns(
        &mut self,
        offset: TzOffsetFn,
        localize: TzLocalizeFn,
        canon: TzCanonFn,
        abbrev: TzAbbrevFn,
    ) {
        self.tz_offset_fn = Some(offset);
        self.tz_localize_fn = Some(localize);
        self.tz_canon_fn = Some(canon);
        self.tz_abbrev_fn = Some(abbrev);
    }

    /// v7.39 (round 502) — the zone enumerator behind `pg_timezone_names`.
    /// Separate from `set_tz_fns` so an embedder that already calls that
    /// one keeps compiling.
    pub fn set_tz_all_fn(&mut self, all: TzAllFn) {
        self.tz_all_fn = Some(all);
    }

    /// Every zone the host knows at `utc_micros`; empty without a hook.
    pub(crate) fn tz_all_at(
        &self,
        utc_micros: i64,
    ) -> alloc::vec::Vec<(alloc::string::String, alloc::string::String, i64, bool)> {
        self.tz_all_fn
            .map_or_else(alloc::vec::Vec::new, |f| f(utc_micros))
    }

    pub fn set_parallel_runner(&mut self, runner: alloc::sync::Arc<dyn ParallelRunner>) {
        self.parallel_runner = ParallelRunnerSlot(Some(runner));
    }

    /// v7.37.15 (Phase C) — allocate a fresh version number for
    /// the next write. Always strictly monotonic + process-wide
    /// shared so concurrent engines on the same process agree on
    /// "tx 17 commits before tx 18". Phase C writer paths call
    /// this once per INSERT / UPDATE / DELETE statement to obtain
    /// the version they'll stamp on the new row's `xmin` (or the
    /// existing row's `xmax`).
    ///
    /// Returns [`XMIN_FROZEN`] when MVCC stamping is intentionally
    /// off (legacy `in_memory` flow / WAL replay): the writer
    /// then takes the legacy frozen-insert short-circuit path
    /// inside `Table::insert_with_xmin`.
    #[must_use]
    pub fn next_writer_version(&self) -> u64 {
        spg_storage::row_header::next_version()
    }

    /// v7.37.15 (Phase C) — version a writer should stamp on
    /// rows produced by the current statement. Inside an explicit
    /// transaction the version is the tx's pre-allocated one (so
    /// every statement in the tx commits atomically at COMMIT);
    /// in autocommit it allocates a fresh version per statement.
    ///
    /// This is the canonical helper engine writers should call
    /// — using it instead of `next_writer_version` ensures
    /// explicit-tx semantics where every row produced by the tx
    /// shares one xmin and concurrent readers don't see partial
    /// state until COMMIT.
    ///
    /// v7.37.15 (Epic W slice 2) — takes `&mut self` so the autocommit
    /// branch can **memoize** its freshly-minted version in
    /// `stmt_writer_version`. `next_writer_version()` is a `fetch_add`,
    /// so without memoization a second call within one statement (the
    /// redo drain post-stamps the captured `RowChange`s) would allocate
    /// a *different* version than the writes used. Memoizing makes the
    /// value stable for the statement's lifetime; it is reset per
    /// `execute_in_with_cancel`, so the counter still advances exactly
    /// once per autocommit statement — identical to before.
    pub fn writer_version_for_current_stmt(&mut self) -> u64 {
        if let Some(tx_id) = self.current_tx
            && let Some(&v) = self.tx_writer_versions.get(&tx_id)
        {
            // 9.2.0 (N4) — inside a savepoint of an in-place transaction,
            // the savepoint's own version.
            return self
                .tx_catalogs
                .get(&tx_id)
                .and_then(|st| st.place_savepoints.last())
                .map_or(v, |(_, s)| *s);
        }
        // Autocommit shape: fresh version, immediately "committed"
        // (no entry in active_writer_versions, so subsequent
        // readers see the row). Memoized for the statement so the
        // redo drain reads back the same version the writes used.
        if let Some(v) = self.stmt_writer_version {
            return v;
        }
        let v = self.next_writer_version();
        self.stmt_writer_version = Some(v);
        v
    }

    /// Construct an engine restored from a previously-snapshotted catalog
    /// (see `snapshot()`).
    pub fn restore(mut catalog: Catalog) -> Self {
        // An image from before 108 numbers its indexes the way its binary
        // did; the engine is what knows that rule.
        if catalog.has_legacy_numbers() {
            let numbered = crate::system_catalog::number_legacy_indexes(&catalog);
            catalog.set_legacy_numbers(numbered);
        }
        Self {
            lock_skip_rows: alloc::vec::Vec::new(),
            section_garbage: Vec::new(),
            statement_fk_claims: Vec::new(),
            stat_keys: crate::lru_map::LruMap::default(),
            rel_lock_waiting: core::sync::atomic::AtomicBool::new(false),
            epq: hashbrown::HashMap::new(),
            observed: None,
            ran_as_rollback: false,
            world: crate::world::WorldRef::Owned(crate::world::World {
                catalog: Self::shared(catalog),
                users: alloc::sync::Arc::new(UserStore::new()),
                publications: publications::Publications::new(),
                subscriptions: subscriptions::Subscriptions::new(),
                statistics: statistics::Statistics::new(),
                commit_epoch: 0,
                meta_views_materialised: false,
                matview_refresh_watermark: alloc::collections::BTreeMap::new(),
                matview_maintainable: alloc::collections::BTreeMap::new(),
                matview_delta_buf: alloc::collections::BTreeMap::new(),
                matview_delta_overflow: alloc::collections::BTreeSet::new(),
                matview_row_map: alloc::collections::BTreeMap::new(),
            }),
            parallel_runner: ParallelRunnerSlot::default(),
            tx_catalogs: BTreeMap::new(),
            current_tx: None,
            session0: SessionBag::default(),
            sessions: Vec::new(),
            session_slots: BTreeMap::new(),
            plan_cache_max: plan_cache::PLAN_CACHE_MAX_ENTRIES,
            shared: alloc::sync::Arc::new(crate::shared::Shared::new()),
            mvcc_inplace: !cfg!(feature = "mvcc-inplace-off"),
            autovacuum: true,
            autovacuum_inline: true,
            tx_writer_versions: BTreeMap::new(),
            stmt_writer_version: None,
            clock: None,
            pending_sleep_us: 0,
            salt_fn: None,
            max_query_rows: None,
            max_query_bytes: None,
            temp_run_factory: None,
            activity_provider: None,
            audit_chain_provider: None,
            audit_verifier: None,
            slow_query_threshold_us: None,
            slow_query_logger: None,
            statement_insert_id: core::sync::atomic::AtomicI64::new(0),
            backend_count_fn: None,
            tz_offset_fn: None,
            tz_localize_fn: None,
            tz_canon_fn: None,
            tz_abbrev_fn: None,
            tz_all_fn: None,
            tx_gucs: BTreeMap::new(),
            trigger_recursion_depth: 0,
            rule_rewrite_active: false,
            env_cfg: testkit::EnvConfig::default(),
            #[cfg(feature = "injection-points")]
            injection_store: alloc::sync::Arc::new(
                crate::testkit::injection::InjectionStore::default(),
            ),
            redo_capture: false,
            committed_row_changes: None,
            row_redo_handover: None,
            row_redo_requested: false,
            split_commit_requested: false,
            commit_may_split: false,
            prepared_commit: None,
            statement_undo: None,
            preparsed: None,
            alone_rows: None,
            last_redo: Vec::new(),
        }
    }

    /// 9.2.0 — make this engine hold what the snapshot `buf` holds, and
    /// keep what the process set up on it.
    ///
    /// A follower bootstrapping from its primary's snapshot replaced its
    /// engine with a new one from [`Self::restore_envelope`], and set only
    /// the clock on it: the time zone lookups, the parallel runner, the
    /// spill storage and the backend callbacks the server installs at boot
    /// were gone, and its transaction slots were numbered from 1 again —
    /// so a client connected before the snapshot arrived shared its slot
    /// with the first transaction the follower replayed, and saw it
    /// aborted (`current transaction is aborted`, forever).
    ///
    /// The data is replaced: the catalog, users, publications,
    /// subscriptions and statistics. Everything that referred to the old
    /// data goes with it — open transactions, row and advisory locks,
    /// materialized-view bookkeeping, cached plans. Sessions, counters and
    /// configuration stay.
    ///
    /// # Errors
    /// `buf` is not a snapshot [`Self::restore_envelope`] reads.
    pub fn install_snapshot(&mut self, buf: &[u8]) -> Result<(), EngineError> {
        let mut fresh = Self::restore_envelope(buf)?;
        let restored = &mut *fresh.world;
        self.world.catalog = core::mem::take(&mut restored.catalog);
        self.world.users = core::mem::take(&mut restored.users);
        self.world.publications = core::mem::take(&mut restored.publications);
        self.world.subscriptions = core::mem::take(&mut restored.subscriptions);
        self.world.statistics = core::mem::take(&mut restored.statistics);
        {
            let mut open = self.shared.open_txs.lock();
            for id in self.tx_catalogs.keys() {
                open.remove(id);
            }
        }
        {
            let mut claims = self.shared.unique_claims.lock();
            let mut fk = self.shared.fk_claims.lock();
            for v in self.tx_writer_versions.values() {
                claims.release(*v);
                fk.release(*v);
            }
        }
        {
            // Only this handle's transactions end here; another handle's
            // version stays in flight until that handle ends it. The
            // rolled-back ones stamped rows of the database being replaced.
            let mut versions = self.shared.tx_versions.lock();
            for v in self.tx_writer_versions.values() {
                versions.active.remove(v);
            }
            versions.aborted.clear();
        }
        self.tx_catalogs.clear();
        self.tx_writer_versions.clear();
        self.tx_gucs.clear();
        self.shared.reset_for_snapshot();
        self.shared.commits.lock().table_last.clear();
        self.world.matview_refresh_watermark.clear();
        self.world.matview_maintainable.clear();
        self.world.matview_delta_buf.clear();
        self.world.matview_delta_overflow.clear();
        self.world.matview_row_map.clear();
        self.world.meta_views_materialised = false;
        // Every open transaction's view is gone; the next statement of any
        // that a client still thinks it has rebases from scratch.
        self.world.commit_epoch = self.world.commit_epoch.wrapping_add(1);
        self.session0.plan_cache.clear();
        for entry in self.sessions.iter_mut().flatten() {
            entry.bag.plan_cache.clear();
        }
        self.install_thread_names();
        Ok(())
    }

    /// Restore an engine + user table from a v4.1 envelope produced
    /// by `snapshot_with_users()`. Falls back to plain catalog-only
    /// restore if the envelope magic isn't present (so v3.x snapshot
    /// files still load). v6.1.2 adds the optional publications
    /// trailer (envelope v3); a v1/v2 envelope deserialises to an
    /// empty publication table.
    pub fn restore_envelope(buf: &[u8]) -> Result<Self, EngineError> {
        match split_envelope(buf) {
            EnvelopeParse::Pair {
                catalog: catalog_bytes,
                users: user_bytes,
                publications: pub_bytes,
                subscriptions: sub_bytes,
                statistics: stats_bytes,
            } => {
                let mut catalog =
                    Catalog::deserialize(catalog_bytes).map_err(EngineError::Storage)?;
                crate::ddl::rebuild_all_excl_indexes(&mut catalog);
                // v7.38.16 — and refill the expression indexes, whose keys
                // the format cannot carry: what is on disk under one was
                // written by a version that stored the wrong values there.
                crate::expr_index::rebuild_all(&mut catalog);
                let users = users::deserialize_users(user_bytes)
                    .map_err(|e| EngineError::Unsupported(alloc::format!("users restore: {e}")))?;
                let publications = match pub_bytes {
                    Some(b) => publications::Publications::deserialize(b).map_err(|e| {
                        EngineError::Unsupported(alloc::format!("publications restore: {e:?}"))
                    })?,
                    None => publications::Publications::new(),
                };
                let subscriptions = match sub_bytes {
                    Some(b) => subscriptions::Subscriptions::deserialize(b).map_err(|e| {
                        EngineError::Unsupported(alloc::format!("subscriptions restore: {e:?}"))
                    })?,
                    None => subscriptions::Subscriptions::new(),
                };
                let statistics = match stats_bytes {
                    Some(b) => statistics::Statistics::deserialize(b).map_err(|e| {
                        EngineError::Unsupported(alloc::format!("statistics restore: {e:?}"))
                    })?,
                    None => statistics::Statistics::new(),
                };
                Ok(Self {
                    lock_skip_rows: alloc::vec::Vec::new(),
                    section_garbage: Vec::new(),
                    statement_fk_claims: Vec::new(),
                    stat_keys: crate::lru_map::LruMap::default(),
                    rel_lock_waiting: core::sync::atomic::AtomicBool::new(false),
                    epq: hashbrown::HashMap::new(),
                    observed: None,
                    ran_as_rollback: false,
                    world: crate::world::WorldRef::Owned(crate::world::World {
                        catalog: Self::shared(catalog),
                        users: alloc::sync::Arc::new(users),
                        publications,
                        subscriptions,
                        statistics,
                        commit_epoch: 0,
                        meta_views_materialised: false,
                        matview_refresh_watermark: alloc::collections::BTreeMap::new(),
                        matview_maintainable: alloc::collections::BTreeMap::new(),
                        matview_delta_buf: alloc::collections::BTreeMap::new(),
                        matview_delta_overflow: alloc::collections::BTreeSet::new(),
                        matview_row_map: alloc::collections::BTreeMap::new(),
                    }),
                    parallel_runner: ParallelRunnerSlot::default(),
                    tx_catalogs: BTreeMap::new(),
                    current_tx: None,
                    session0: SessionBag::default(),
                    sessions: Vec::new(),
                    session_slots: BTreeMap::new(),
                    plan_cache_max: plan_cache::PLAN_CACHE_MAX_ENTRIES,
                    shared: alloc::sync::Arc::new(crate::shared::Shared::new()),
                    mvcc_inplace: !cfg!(feature = "mvcc-inplace-off"),
                    autovacuum: true,
                    autovacuum_inline: true,
                    tx_writer_versions: BTreeMap::new(),
                    stmt_writer_version: None,
                    clock: None,
                    pending_sleep_us: 0,
                    salt_fn: None,
                    max_query_rows: None,
                    max_query_bytes: None,
                    temp_run_factory: None,
                    activity_provider: None,
                    audit_chain_provider: None,
                    audit_verifier: None,
                    slow_query_threshold_us: None,
                    slow_query_logger: None,
                    statement_insert_id: core::sync::atomic::AtomicI64::new(0),
                    backend_count_fn: None,
                    tz_offset_fn: None,
                    tz_localize_fn: None,
                    tz_canon_fn: None,
                    tz_abbrev_fn: None,
                    tz_all_fn: None,
                    tx_gucs: BTreeMap::new(),
                    trigger_recursion_depth: 0,
                    rule_rewrite_active: false,
                    env_cfg: testkit::EnvConfig::default(),
                    #[cfg(feature = "injection-points")]
                    injection_store: alloc::sync::Arc::new(
                        crate::testkit::injection::InjectionStore::default(),
                    ),
                    redo_capture: false,
                    committed_row_changes: None,
                    row_redo_handover: None,
                    row_redo_requested: false,
                    split_commit_requested: false,
                    commit_may_split: false,
                    prepared_commit: None,
                    statement_undo: None,
                    preparsed: None,
                    alone_rows: None,
                    last_redo: Vec::new(),
                })
            }
            EnvelopeParse::CrcMismatch { expected, computed } => {
                Err(EngineError::Storage(StorageError::Corrupt(alloc::format!(
                    "snapshot envelope CRC32 mismatch (expected={expected:#010x}, computed={computed:#010x})"
                ))))
            }
            EnvelopeParse::Bare => {
                let mut catalog = Catalog::deserialize(buf).map_err(EngineError::Storage)?;
                crate::ddl::rebuild_all_excl_indexes(&mut catalog);
                // v7.38.16 — and refill the expression indexes, whose keys
                // the format cannot carry: what is on disk under one was
                // written by a version that stored the wrong values there.
                crate::expr_index::rebuild_all(&mut catalog);
                Ok(Self::restore(catalog))
            }
        }
    }

    pub fn users(&self) -> &UserStore {
        &self.world.users
    }

    /// v7.39 (round 279) / 9.2.0 — the calling THREAD acts for session
    /// `id` from here on: every read and write of session state it makes
    /// goes to `id`'s entry, created on first sight. The server calls this
    /// before every statement; embedded hosts never do and stay on
    /// session 0.
    ///
    /// Until 9.2.0 this installed the session INTO the engine, which held
    /// one: a statement ran in whichever session was installed last, and a
    /// reader under the shared lock could not install at all. See
    /// `session_scope`. Each session also keeps its own plan cache now,
    /// so a switch no longer throws every plan away.
    pub fn set_current_session(&mut self, id: u32) {
        let slot = if id == 0 {
            0
        } else {
            match self.session_slots.get(&id) {
                Some(&slot) => slot,
                None => self.open_session(id),
            }
        };
        session_scope::set_current(session_scope::ThreadSession { id, slot });
        self.install_thread_names();
    }

    /// Give session `id` a slot, reusing an emptied one.
    fn open_session(&mut self, id: u32) -> usize {
        let mut bag = SessionBag::default();
        bag.plan_cache.set_max_entries(self.plan_cache_max);
        let entry = Some(SessionEntry { id, bag });
        let slot = match self.sessions.iter().position(Option::is_none) {
            Some(free) => {
                self.sessions[free] = entry;
                free
            }
            None => {
                self.sessions.push(entry);
                self.sessions.len() - 1
            }
        };
        self.session_slots.insert(id, slot);
        slot
    }

    /// The slot of the session the calling thread acts for, or `None` for
    /// session 0 — which is also where a thread lands whose session this
    /// engine does not know (it ended, or it belongs to another engine the
    /// same thread drove).
    fn resolved_session_slot(&self) -> Option<usize> {
        let t = session_scope::current();
        if t.id == 0 {
            return None;
        }
        if let Some(Some(e)) = self.sessions.get(t.slot)
            && e.id == t.id
        {
            return Some(t.slot);
        }
        self.session_slots.get(&t.id).copied()
    }

    /// The state of the session the calling thread acts for.
    pub(crate) fn sess(&self) -> &SessionBag {
        match self
            .resolved_session_slot()
            .and_then(|s| self.sessions.get(s))
        {
            Some(Some(e)) => &e.bag,
            _ => &self.session0,
        }
    }

    /// [`Engine::sess`], for writing.
    /// 9.2.0 — [`Self::sess_mut`] for a change to what the session's image
    /// holds (its parameters, dialect, string-escape and `sql_mode` flags):
    /// counts the change, so the image is published again. Every such
    /// change goes through here; a debug build checks it at every section
    /// end.
    pub(crate) fn sess_settings_mut(&mut self) -> &mut SessionBag {
        let bag = self.sess_mut();
        bag.settings_gen += 1;
        bag
    }

    pub(crate) fn sess_mut(&mut self) -> &mut SessionBag {
        let slot = self.resolved_session_slot();
        match slot.and_then(|s| self.sessions.get_mut(s)) {
            Some(Some(e)) => &mut e.bag,
            _ => &mut self.session0,
        }
    }

    /// The id of the session the calling thread acts for.
    pub(crate) fn session_id(&self) -> u32 {
        match self
            .resolved_session_slot()
            .and_then(|s| self.sessions.get(s))
        {
            Some(Some(e)) => e.id,
            _ => 0,
        }
    }

    /// Every session's id and state, the default one first.
    pub(crate) fn all_sessions_with_ids(&self) -> impl Iterator<Item = (u32, &SessionBag)> {
        core::iter::once((0, &self.session0))
            .chain(self.sessions.iter().flatten().map(|e| (e.id, &e.bag)))
    }

    /// Every session's state, the default one first.
    pub(crate) fn all_sessions_mut(&mut self) -> impl Iterator<Item = &mut SessionBag> {
        core::iter::once(&mut self.session0)
            .chain(self.sessions.iter_mut().flatten().map(|e| &mut e.bag))
    }

    /// Every session's cached plans that read `table` go: the table is
    /// shared, the caches are per session.
    ///
    /// 9.2.0 — and the other connections' sessions, which live in their
    /// own engine handles, learn it from the shared plan epoch: theirs
    /// clear before their next lookup.
    pub(crate) fn evict_plans_referencing(&mut self, table: &str) {
        let epoch = self.bump_plan_epoch();
        for bag in self.all_sessions_mut() {
            bag.plan_cache.evict_referencing(table);
            bag.saw_plan_epoch(epoch);
        }
    }

    /// 9.2.0 — every session's cached plans may be stale; see
    /// `Shared::plan_epoch`. Returns the new epoch.
    pub(crate) fn bump_plan_epoch(&self) -> u64 {
        self.shared
            .plan_epoch
            .fetch_add(1, core::sync::atomic::Ordering::Relaxed)
            + 1
    }

    /// Put this session's name context on the calling thread, so the
    /// catalog resolves names the way the session would.
    fn install_thread_names(&self) {
        #[cfg(feature = "std")]
        spg_storage::name_context::install_for_thread(Some(self.sess().names.clone()));
    }

    /// v7.39 (round 436) — the catalog-name prefix session `id` stores its
    /// TEMPORARY tables under. Mirrors PG's per-session `pg_temp_N` schema;
    /// the leading underscores keep it out of any name a client can write.
    fn temp_prefix_for(id: u32) -> String {
        alloc::format!("__spg_temp_{id}__")
    }

    /// v7.38.14 — which session's temporary namespace does this catalog
    /// name belong to, if any? The inverse of `session_temp_name`, so the
    /// system catalog can report `pg_temp_N` for it instead of `public`.
    pub(crate) fn temp_session_of(catalog_name: &str) -> Option<u32> {
        let rest = catalog_name.strip_prefix("__spg_temp_")?;
        let (id, _) = rest.split_once("__")?;
        id.parse().ok()
    }

    /// The catalog name this session's TEMPORARY table `logical` takes.
    pub(crate) fn session_temp_name(&self, logical: &str) -> String {
        alloc::format!("{}{logical}", Self::temp_prefix_for(self.session_id()))
    }

    /// v7.39 (round 436) — point every catalog this session can reach at its
    /// temp namespace, or at none when it owns no temporary tables (so a
    /// session that never made one pays a single `Option` check per lookup).
    /// Both the committed catalog and any open transaction's shadow are set:
    /// a temp table created inside a transaction must resolve there too.
    /// v7.39.2 — install this session's relation-name comparison into
    /// the catalog, which is shared while the dialect is not.
    ///
    /// Same shape as [`Engine::refresh_temp_prefix`] and for the same
    /// reason: one catalog serves every connection, so the per-session
    /// answer has to be re-installed on each switch — into the main
    /// catalog AND into every open transaction's shadow.
    ///
    /// MySQL compares relation names without case (this is its
    /// `lower_case_table_names = 1`, which is what SPG reports now).
    /// PostgreSQL does not: `"MyTable"` and `mytable` are two relations
    /// there, so a PG session leaves it off.
    /// Does this session compare relation names without case?
    ///
    /// v7.39.2 — what `@@lower_case_table_names` reports, live rather
    /// than as a constant. It answered `0` — "names are case-sensitive
    /// and preserved" — while an unquoted name was being folded, which
    /// is a claim SPG did not keep either way.
    /// Does this session let a non-aggregated column past a GROUP BY?
    ///
    /// v7.39.2 — the answer used to be "yes, whenever the dialect is
    /// MySQL", ignoring `sql_mode` entirely, so it was yes even under
    /// MySQL's own default list which forbids it.
    #[must_use]
    pub fn group_by_is_loose(&self) -> bool {
        self.sess().speaks_mysql && !self.sess().mysql_only_full_group_by
    }

    #[must_use]
    pub fn folds_relation_names(&self) -> bool {
        self.sess().speaks_mysql
    }

    /// v7.39.2 — a MySQL session compares relation names without case.
    pub(crate) fn refresh_name_folding(&mut self) {
        let on = self.sess().speaks_mysql;
        self.update_session_names(|n| n.case_insensitive_names = on);
    }

    /// v7.39 (round 436) — the session's temporary namespace, live only
    /// once it owns a temporary relation (a session that never made one
    /// pays a single `Option` check per lookup).
    pub(crate) fn refresh_temp_prefix(&mut self) {
        let bag = self.sess();
        let prefix = if bag.temp_tables.is_empty()
            && bag.temp_sequences.is_empty()
            && bag.temp_views.is_empty()
        {
            None
        } else {
            Some(Self::temp_prefix_for(self.session_id()))
        };
        self.update_session_names(|n| n.temp_prefix = prefix);
    }

    /// 9.0.0 (C8) — the database this session is connected to.
    ///
    /// A name `CREATE DATABASE` made owns its own relations; any other
    /// name is the datadir's own database, which is what every
    /// connection reached before this and what keeps an existing
    /// deployment — where nothing ever ran `CREATE DATABASE` — seeing
    /// its own tables.
    pub(crate) fn refresh_database(&mut self) {
        let named = self.session_param("spg.database").map(String::from);
        let db = named.filter(|n| self.world.catalog.created_databases().contains(n));
        self.update_session_names(|n| n.database = db);
    }

    /// 9.0.0 (C9) — this session's `search_path`, as the ordered list of
    /// schemas an unqualified name is looked for in.
    ///
    /// The GUC's spelling is PostgreSQL's — a comma-separated list whose
    /// entries may be quoted, where `$user` is the session user and
    /// `pg_temp` / `pg_catalog` are resolved before it by their own
    /// rules.
    pub(crate) fn refresh_search_path(&mut self) {
        let raw = self
            .session_param("search_path")
            .map_or_else(|| String::from("\"$user\", public"), String::from);
        let user = String::from(self.session_user());
        let mut path: Vec<String> = Vec::new();
        for entry in raw.split(',') {
            let e = entry.trim().trim_matches('"');
            if e.is_empty()
                || e.eq_ignore_ascii_case("pg_temp")
                || e.eq_ignore_ascii_case("pg_catalog")
            {
                continue;
            }
            let name = if e == "$user" {
                user.clone()
            } else {
                String::from(e)
            };
            if !path.contains(&name) {
                path.push(name);
            }
        }
        self.update_session_names(|n| n.search_path = path);
    }

    /// 9.2.0 — change what this session's names resolve against, and make
    /// the change live on the calling thread.
    ///
    /// Until 9.2.0 each answer was installed INTO the catalog and every
    /// open transaction's shadow, all shared by every connection; see
    /// `spg_storage::name_context`. A `no_std` host has one session and
    /// no threads, so there the catalogs still carry it.
    fn update_session_names(
        &mut self,
        f: impl FnOnce(&mut spg_storage::name_context::NameContext),
    ) {
        f(alloc::sync::Arc::make_mut(&mut self.sess_mut().names));
        #[cfg(not(feature = "std"))]
        {
            let n = (*self.sess().names).clone();
            let catalogs = core::iter::once(&mut self.world.catalog)
                .chain(self.tx_catalogs.values_mut().map(|t| &mut t.catalog));
            for c in catalogs {
                c.set_search_path(n.search_path.clone());
                c.set_temp_prefix(n.temp_prefix.clone());
                c.set_database(n.database.clone());
                c.set_case_insensitive_names(n.case_insensitive_names);
            }
        }
        self.install_thread_names();
    }

    /// v7.39 (round 279) — a connection has gone away: drop its parked
    /// state and release every advisory lock it still held, which is
    /// what PG does at backend exit.
    pub fn end_session(&mut self, id: u32) {
        // 9.2.0 — a NOTIFY must stop reaching it, whatever else happens,
        // and no copy of the log is handed its settings any more.
        self.shared.listeners.lock().retain(|_, ids| {
            ids.remove(&id);
            !ids.is_empty()
        });
        self.shared.session_images.lock().remove(&id);
        // 9.2.0 — and what its statements noted while they waited.
        self.clear_epq_of_session(id);
        self.clear_wait_note_of(id);
        // v7.39 (round 436) — a TEMPORARY table dies with its session, in
        // both PG and MySQL, and so (round 469) do TEMPORARY sequences and
        // views, which PG also drops at backend exit. Done before the
        // session's state goes, since that is what knows what it owns.
        let slot = if id == 0 {
            None
        } else {
            match self.session_slots.get(&id) {
                Some(&slot) => Some(slot),
                None => {
                    self.shared
                        .advisory_locks
                        .lock()
                        .retain(|_, (owner, _)| *owner != id);
                    return;
                }
            }
        };
        let bag = match slot.and_then(|s| self.sessions.get(s)) {
            Some(Some(e)) => &e.bag,
            _ => &self.session0,
        };
        let owned: Vec<String> = bag.temp_tables.iter().cloned().collect();
        let owned_seqs: Vec<String> = bag.temp_sequences.iter().cloned().collect();
        let owned_views: Vec<String> = bag.temp_views.iter().cloned().collect();
        let prefix = Self::temp_prefix_for(id);
        for logical in owned {
            let mangled = alloc::format!("{prefix}{logical}");
            self.world.catalog.drop_table(&mangled);
        }
        for logical in owned_seqs {
            let mangled = alloc::format!("{prefix}{logical}");
            self.world.catalog.drop_sequence(&mangled);
        }
        for logical in owned_views {
            let mangled = alloc::format!("{prefix}{logical}");
            self.world.catalog.drop_view(&mangled);
        }
        match slot {
            Some(slot) => {
                if let Some(entry) = self.sessions.get_mut(slot) {
                    *entry = None;
                }
                self.session_slots.remove(&id);
            }
            None => {
                let mut fresh = SessionBag::default();
                fresh.plan_cache.set_max_entries(self.plan_cache_max);
                self.session0 = fresh;
            }
        }
        self.shared
            .advisory_locks
            .lock()
            .retain(|_, (owner, _)| *owner != id);
        // 9.2.0 — and its table locks, held or waited for.
        {
            let mut locks = self.shared.locks.lock();
            locks.release_relations_of(id);
            self.shared.rel_strong.store(
                locks.strong_relation_locks(),
                core::sync::atomic::Ordering::Release,
            );
        }
        if session_scope::current().id == id {
            session_scope::set_current(session_scope::ThreadSession::DEFAULT);
            self.install_thread_names();
        }
    }

    /// v7.39 (round 302, V15) — force the current session's string-literal
    /// dialect. A MySQL-protocol connection defaults to MySQL semantics
    /// (backslash is an escape: `'\n'` is a newline), which PG's own
    /// default (`standard_conforming_strings = on`) does not do. The
    /// mysql-wire shim calls this once, right after installing its
    /// session, so a client that never sends `SET sql_mode` still gets
    /// MySQL string handling; a later `SET sql_mode='NO_BACKSLASH_ESCAPES'`
    /// flips it back through the normal SET path. Clearing the plan cache
    /// mirrors [`set_current_session`] — the same SQL text lexes
    /// differently once the flag moves.
    /// Is this session in MySQL dialect right now?
    ///
    /// v7.38.17 — a test harness cannot take a file's word for which
    /// dialect it runs in. `SET sql_mode = 'STRICT_TRANS_TABLES'` puts a
    /// session into MySQL semantics mid-file, so six corpus files were
    /// entering MySQL through a door no directive named, and a harness
    /// that read the directive reported them as PostgreSQL. Ask the
    /// session, do not parse the script.
    /// How this session's SQL text is to be read.
    ///
    /// v7.39 — the parser used to be handed `backslash_escapes` alone,
    /// so `"…"` was an identifier in every session. One place decides
    /// both axes now, and both come from the same `sql_mode`.
    #[must_use]
    pub fn sql_dialect(&self) -> spg_sql::lexer::Dialect {
        spg_sql::lexer::Dialect {
            backslash_escapes: self.sess().backslash_escapes,
            // A PG session is never in ANSI_QUOTES' scope: `"…"` is an
            // identifier there. Keyed on `speaks_mysql`, not on the
            // escapes flag — `NO_BACKSLASH_ESCAPES` turns the latter off
            // without making the session any less MySQL.
            double_quoted_identifiers: !self.sess().speaks_mysql || self.sess().mysql_ansi_quotes,
            speaks_mysql: self.sess().speaks_mysql,
        }
    }

    /// Put this session into the MySQL dialect — every axis of it.
    ///
    /// v7.39.2 — this used to set only `speaks_mysql`, so a caller had
    /// to remember `set_backslash_escapes(true)` as well. The mysql-wire
    /// did; the three-engine differential's own harness did not, and the
    /// first fixture that depended on the OTHER axis — `"…"` opening a
    /// string — failed against both oracles while the harness believed
    /// it had switched dialects. Two calls meaning one thing is the
    /// hazard; this is the one call.
    /// v7.39.2 — the databases a MySQL session lists.
    ///
    /// MySQL's system schemas, the database this connection is on, and
    /// every name `CREATE DATABASE` has been asked for — the same set
    /// `pg_database` answers with, plus the four MySQL always shows. One
    /// rule, because `SHOW DATABASES` and
    /// `information_schema.schemata` are the same question asked twice
    /// and they used to disagree with each other AND with `pg_database`.
    #[must_use]
    pub(crate) fn listed_database_names(
        &self,
    ) -> alloc::collections::BTreeSet<alloc::string::String> {
        let mut names: alloc::collections::BTreeSet<alloc::string::String> =
            ["information_schema", "mysql", "performance_schema", "sys"]
                .into_iter()
                .map(alloc::string::String::from)
                .collect();
        names.insert(
            self.sess()
                .session_params
                .get("spg.database")
                .cloned()
                .unwrap_or_else(|| alloc::string::String::from("spg")),
        );
        for n in self.world.catalog.created_databases() {
            names.insert(n.clone());
        }
        names
    }

    /// v7.39.2 — the schema name a MySQL session's own tables live under.
    ///
    /// MySQL's schema IS its database, and the canonical reflection
    /// query is `WHERE table_schema = DATABASE()`. SPG answered
    /// PostgreSQL's `public` there, so that query — Django's
    /// introspection, Rails' schema dumper, every JDBC browser — matched
    /// nothing and reported a database with no tables in it. One
    /// database is served whatever the name, so the tables appear under
    /// the name this session is using, which is the same rule
    /// `SHOW DATABASES` and `USE` already follow.
    #[must_use]
    pub(crate) fn mysql_schema_name(&self) -> alloc::string::String {
        self.sess()
            .session_params
            .get("spg.database")
            .cloned()
            .unwrap_or_else(|| alloc::string::String::from("spg"))
    }

    /// v7.39.2 — name the database this session is on.
    ///
    /// One database is served whatever the name (see `CREATE DATABASE`),
    /// so this records the NAME and nothing else — which is the half a
    /// client can observe, through `DATABASE()` on the MySQL wire and
    /// `current_database()` on PostgreSQL's.
    pub fn set_session_database(&mut self, name: &str) {
        self.set_session_param(
            alloc::string::String::from("spg.database"),
            spg_sql::ast::SetValue::String(alloc::string::String::from(name)),
        );
    }

    pub fn set_mysql_wire_session(&mut self) {
        self.set_mysql_dialect(true);
    }

    /// Enter or leave the MySQL dialect — every axis of it, in one call.
    ///
    /// v7.39.2 — the way in used to be `set_backslash_escapes(true)`,
    /// which stopped meaning this when the escape rule and the dialect
    /// were split. Leaving restores the same defaults a dropped session
    /// restores, so a harness that switches back and forth cannot leave
    /// one axis behind.
    pub fn set_mysql_dialect(&mut self, on: bool) {
        self.set_backslash_escapes(on);
        if on == self.sess().speaks_mysql {
            return;
        }
        self.sess_settings_mut().speaks_mysql = on;
        if !on {
            self.sess_settings_mut().mysql_strict = true;
            self.sess_settings_mut().mysql_ansi_quotes = false;
            self.sess_settings_mut().mysql_only_full_group_by = true;
        }
        self.sess_mut().plan_cache.clear();
        self.refresh_name_folding();
    }

    pub fn in_mysql_dialect(&self) -> bool {
        self.sess().speaks_mysql
    }

    pub fn set_backslash_escapes(&mut self, flag: bool) {
        if flag != self.sess().backslash_escapes {
            self.sess_settings_mut().backslash_escapes = flag;
            self.sess_mut().plan_cache.clear();
        }
    }

    /// v7.39 (round 279) — take an advisory lock. Returns false only
    /// when ANOTHER session holds it; re-taking one this session
    /// already holds bumps a depth counter, as in PG.
    pub(crate) fn advisory_try_lock(&mut self, key: i64) -> bool {
        let me = self.session_id();
        let mut held = self.shared.advisory_locks.lock();
        match held.get_mut(&key) {
            Some((owner, depth)) if *owner == me => {
                *depth += 1;
                true
            }
            Some(_) => false,
            None => {
                held.insert(key, (me, 1));
                true
            }
        }
    }

    /// Release one level, `false` when this session does not hold it.
    ///
    /// v7.38.19 — and warn when it does not, which PostgreSQL does and
    /// this did not. Measured on PG 18.4:
    ///
    /// ```text
    /// WARNING:  you don't own a lock of type ExclusiveLock
    ///  pg_advisory_unlock
    ///  f
    /// ```
    ///
    /// The comment here used to record the missing warning as a delta
    /// and leave it. Measuring the delta to close it turned up a second
    /// one it had never mentioned: the column was called `?column?`
    /// rather than `pg_advisory_unlock`, and so was every other
    /// statement-resolved call. A recorded delta says what someone
    /// noticed, not what is true.
    pub(crate) fn advisory_unlock(&mut self, key: i64) -> bool {
        let me = self.session_id();
        let mut held = self.shared.advisory_locks.lock();
        match held.get_mut(&key) {
            Some((owner, depth)) if *owner == me => {
                *depth -= 1;
                if *depth == 0 {
                    held.remove(&key);
                }
                true
            }
            _ => {
                drop(held);
                self.warning(alloc::string::String::from(
                    "you don't own a lock of type ExclusiveLock",
                ));
                false
            }
        }
    }

    /// Release every advisory lock this session holds.
    pub(crate) fn advisory_unlock_all(&mut self) {
        let me = self.session_id();
        self.shared
            .advisory_locks
            .lock()
            .retain(|_, (owner, _)| *owner != me);
    }

    /// v7.39 (round 417) — the current session's id (for MySQL
    /// `IS_USED_LOCK`, which reports the connection that holds a lock).
    /// v7.39 (round 430) — read one of this session's MySQL USER
    /// variables. `None` when it was never set, which the caller turns
    /// into NULL (MariaDB reads an unset user variable as NULL).
    pub(crate) fn user_var(&self, name: &str) -> Option<&spg_storage::Value<'static>> {
        self.sess().user_vars.get(name)
    }

    pub(crate) fn current_session_id(&self) -> u32 {
        self.session_id()
    }

    /// 9.2.0 — the session the calling thread acts for; see
    /// [`Engine::set_current_session`]. A host that runs statements on
    /// behalf of other connections (a commit-queue leader) reads it to
    /// come back to its own afterwards.
    #[must_use]
    pub fn current_session(&self) -> u32 {
        self.session_id()
    }

    /// v7.39 (round 417) — who holds an advisory-lock key (any session id),
    /// or `None` when nobody holds it. Used by MySQL `IS_USED_LOCK` and to
    /// separate `RELEASE_LOCK`'s "not held by anyone" (returns NULL) from
    /// "held by someone else" (returns 0).
    pub(crate) fn advisory_holder(&self, key: i64) -> Option<u32> {
        self.shared
            .advisory_locks
            .lock()
            .get(&key)
            .map(|(owner, _)| *owner)
    }

    /// v7.39 (round 417) — MySQL `RELEASE_ALL_LOCKS()` returns the number of
    /// locks it released; PG's `pg_advisory_unlock_all()` returns void.
    pub(crate) fn advisory_unlock_all_count(&mut self) -> i32 {
        let me = self.session_id();
        // Total depth held by this session, so re-locked keys count as many.
        let mut n: i32 = 0;
        for (_, (owner, depth)) in self.shared.advisory_locks.lock().iter() {
            if *owner == me {
                n = n.saturating_add(*depth as i32);
            }
        }
        self.shared
            .advisory_locks
            .lock()
            .retain(|_, (owner, _)| *owner != me);
        n
    }

    #[must_use]
    pub const fn with_clock(mut self, clock: ClockFn) -> Self {
        self.clock = Some(clock);
        self
    }

    /// v7.40.12 — take the microseconds this statement's `pg_sleep`
    /// calls asked for, and clear the request.
    ///
    /// The HOST does the sleeping, after it has dropped the engine
    /// guard. Sleeping inside the engine would hold the shared lock for
    /// the whole duration and stall every writer; PG's `pg_sleep`
    /// stalls nobody. The result does not depend on the sleep — PG's
    /// `pg_sleep` returns void whatever happens — so deferring it to
    /// the host changes only WHEN the client is answered, which is the
    /// entire observable point of the function.
    pub fn take_pending_sleep_us(&mut self) -> u64 {
        core::mem::take(&mut self.pending_sleep_us)
    }

    /// v7.40.12 — record a `pg_sleep` request; see
    /// [`Self::take_pending_sleep_us`].
    pub(crate) fn request_sleep_us(&mut self, micros: u64) {
        self.pending_sleep_us = self.pending_sleep_us.saturating_add(micros);
    }

    /// Builder: attach an OS-backed RNG for per-user password salts.
    /// The host (`spg-server`) typically wires this to `/dev/urandom`.
    #[must_use]
    pub const fn with_salt_fn(mut self, f: SaltFn) -> Self {
        self.salt_fn = Some(f);
        self
    }

    /// v7.38 元机制 D — install a frozen [`testkit::EnvConfig`] snapshot.
    ///
    /// Hosts (spg-server, spg-embedded, tests) call this once at engine
    /// init with either `EnvConfig::from_env()` (production-with-test-vars)
    /// or `EnvConfig::builder()....build()` (programmatic). After
    /// construction the engine never reads env vars; all test-mode
    /// behaviour flows through `self.env_cfg()`.
    #[must_use]
    pub fn with_env_cfg(mut self, env_cfg: testkit::EnvConfig) -> Self {
        // r1051 — a configured seed reaches `random()` too, not only
        // the `rng_seed()` accessor: the D-mechanism's "single seed
        // source" claim, made true at the SQL level (first pin_v738_
        // catch). Production engines carry no seed and never touch
        // the PRNG state here.
        if let Some(seed) = env_cfg.random_seed {
            crate::eval::math::prng_install_seed(seed);
        }
        // r1058 — `SPG_TEST_FIXED_CLOCK_MICROS` pins the clock for
        // hosts that read GUCs from env instead of calling
        // `with_clock` (the server). Process-global by necessity: a
        // `ClockFn` is a plain fn pointer and cannot capture.
        if let Some(micros) = env_cfg.fixed_clock_micros {
            FIXED_CLOCK_MICROS.store(micros, core::sync::atomic::Ordering::Relaxed);
            self = self.with_clock(fixed_clock_from_env);
        }
        self.env_cfg = env_cfg;
        self
    }

    /// v7.38 元机制 D — frozen test-mode GUC snapshot. Hot paths gate
    /// nondeterministic surfaces on fields of this struct; production
    /// default keeps every field at `false / None / Auto` so the
    /// optimiser can const-fold the gate.
    pub fn env_cfg(&self) -> &testkit::EnvConfig {
        &self.env_cfg
    }

    /// v7.38 元机制 D acceptor — single seed source for every
    /// nondeterministic engine subsystem (hash builders, randomised
    /// tie-breakers, …). Honour `SPG_TEST_RANDOM_SEED=N` when set;
    /// otherwise derive from the engine's wall clock (production) or
    /// fall back to a fixed sentinel when the host hasn't installed
    /// a clock. Two engines built with the same builder seed return
    /// byte-equal output for the same query.
    /// See `xtests/sigil/test-mode-gucs.md`.
    pub fn rng_seed(&self) -> u64 {
        if let Some(seed) = self.env_cfg.random_seed {
            return seed;
        }
        match self.clock {
            Some(f) => f() as u64,
            // Production engines without a clock installed get a fixed
            // non-zero sentinel; same shape as PG's `random()` start
            // state under a `setseed(0)`.
            None => 0xBAD_5EED_DEAD_BEEF,
        }
    }

    /// v7.38 P0 元机制 A — push this engine's `InjectionStore` onto
    /// the thread-local stack so any `injection_point!()` reached
    /// during the returned guard's lifetime resolves against this
    /// engine. Mirrors PG's per-backend injection table.
    ///
    /// Returns a no-op guard when the `injection-points` feature is
    /// off so call sites don't need `#[cfg]`.
    pub fn enter_injection_scope(&self) -> crate::testkit::injection::InjectionGuard {
        #[cfg(feature = "injection-points")]
        {
            crate::testkit::injection::enter_scope(&self.injection_store)
        }
        #[cfg(not(feature = "injection-points"))]
        {
            crate::testkit::injection::new_guard()
        }
    }

    /// v7.38 P0 元机制 A — expose the per-engine store so tests can
    /// query notice counts / detach actions without parsing SQL
    /// output. Only present when the feature is on.
    #[cfg(feature = "injection-points")]
    pub fn injection_store(&self) -> alloc::sync::Arc<crate::testkit::injection::InjectionStore> {
        self.injection_store.clone()
    }

    /// Builder: cap the number of rows a single SELECT may return.
    /// Exceeding the cap raises `EngineError::RowLimitExceeded` —
    /// the bound is checked inside the executor so a runaway
    /// catalog scan can't allocate millions of rows before the
    /// server gets a chance to reject the result.
    #[must_use]
    pub const fn with_max_query_rows(mut self, n: usize) -> Self {
        self.max_query_rows = Some(n);
        self
    }

    /// Builder: cap the approximate heap bytes a single SELECT's
    /// join/filter materialisation may hold. Exceeding the cap
    /// raises `EngineError::QueryBytesExceeded`. Rows are the wrong
    /// unit when one row carries a multi-MB body (mailrs round-26:
    /// 1000-row batches of full mail text walked a 15 GiB host into
    /// reclaim livelock without ever tripping a row ceiling).
    #[must_use]
    pub const fn with_max_query_bytes(mut self, n: usize) -> Self {
        self.max_query_bytes = Some(n);
        self
    }

    /// The *committed* catalog. Note: during a transaction this returns the
    /// pre-TX state — `SELECT` inside a TX goes through `execute()` and reads
    /// the shadow. Tests that inspect outside-TX state should use this.
    pub fn catalog(&self) -> &Catalog {
        &self.world.catalog
    }

    /// Capture a frozen view of the committed engine state. Catalog
    /// is O(1) Arc bump; trailers are cheap clones. Decouples "capture"
    /// (needs &Engine) from "serialize" (CPU, no engine access) — the
    /// seam the background-checkpoint worker rides in CoW-2.
    pub fn snapshot_data(&self) -> EngineSnapshot {
        EngineSnapshot {
            catalog: self.committed_catalog(),
            users: self.world.users.clone(),
            publications: self.world.publications.clone(),
            subscriptions: self.world.subscriptions.clone(),
            statistics: self.world.statistics.clone(),
        }
    }

    /// 9.2.0 (N4) — the committed catalog as a checkpoint, a backup or a
    /// follower must hold it: without the rows of transactions still in
    /// flight. An in-place transaction's rows sit in the committed tables
    /// under its versions; an image that kept them would, once loaded
    /// where those versions mean nothing, show them as committed. Each is
    /// taken back on the copy, as a rollback would.
    fn committed_catalog(&self) -> Catalog {
        let mut catalog = self.world.catalog.clone();
        let active: Vec<u64> = self
            .shared
            .tx_versions
            .lock()
            .active
            .keys()
            .copied()
            .collect();
        for v in active {
            let keys: Vec<String> = catalog
                .iter_tables()
                .filter(|t| t.wrote_as(v))
                .map(|t| t.schema().name.clone())
                .collect();
            for key in keys {
                if let Some(t) = catalog.get_by_key_mut(&key) {
                    t.undo_version(v);
                }
            }
        }
        catalog
    }

    /// Serialize the *committed* catalog to bytes. v0.6 was full-snapshot; v0.9
    /// adds the rule that an open TX's shadow is never snapshotted — only the
    /// post-COMMIT state is persisted. v4.1 wraps the catalog in an envelope
    /// when there are users to persist; an empty user table snapshots as the
    /// bare catalog format (backwards-compat with v3.x readers). v6.1.2
    /// adds publications to the envelope condition: either non-empty
    /// users OR non-empty publications now triggers the envelope path.
    pub fn snapshot(&self) -> Vec<u8> {
        self.snapshot_data().serialize()
    }

    /// True when at least one TX slot is in flight. v4.41.1 runtime
    /// invariant: at most one slot active at a time (dispatch holds
    /// `engine.write()` across the entire wrap). v4.42 will let this
    /// return true with multiple slots concurrently.
    /// Whether ANY connection has a transaction open — the question a
    /// checkpoint, the freezer and autovacuum ask. (Whether THIS
    /// connection has one is `is_tx_open` of its slot.)
    pub fn in_transaction(&self) -> bool {
        !self.shared.open_txs.lock().is_empty()
    }

    /// 9.2.0 — record what other connections may read of `tx_id` (see
    /// `shared::TxSummary`); again whenever its isolation, access mode or
    /// held snapshot changes.
    pub(crate) fn publish_tx(&self, tx_id: TxId) {
        let Some(st) = self.tx_catalogs.get(&tx_id) else {
            return;
        };
        let summary = crate::shared::TxSummary {
            serializable_rw: st.isolation == spg_sql::ast::IsolationLevel::Serializable
                && !st.read_only,
            snapshot_version: st.cached_snapshot.as_ref().map(|s| s.version),
            xact_start_us: st.xact_start_micros,
        };
        self.shared.open_txs.lock().insert(tx_id, summary);
    }

    /// 9.2.0 — end `tx_id`'s slot: its state, and its entry among the
    /// open transactions other connections see. Every end of a
    /// transaction goes through here.
    pub(crate) fn remove_tx_state(&mut self, tx_id: TxId) -> Option<TxState> {
        self.shared.open_txs.lock().remove(&tx_id);
        self.tx_catalogs.remove(&tx_id)
    }

    /// v7.37 C.5 (A.2) — per-connection in-transaction test. A given
    /// connection is "in a transaction" iff its own `tx_id` has an open
    /// shadow slot. Unlike [`in_transaction`] (which is true if *any* tx is
    /// open), this lets concurrent connections each carry their own explicit
    /// transaction without colliding on the global slot. `IMPLICIT_TX` never
    /// has a persistent slot (autocommit reads/writes the main catalog), so
    /// this is false for the autocommit id.
    pub fn is_tx_open(&self, tx_id: TxId) -> bool {
        self.tx_catalogs.contains_key(&tx_id)
    }

    /// 9.0.4 — when this slot's transaction began, if it has one open.
    ///
    /// What PostgreSQL's `pg_stat_activity.xact_start` reports. SPG
    /// reported the CONNECTION's start there, on the rows where it
    /// reported anything at all.
    #[must_use]
    pub fn xact_start_micros(&self, tx_id: TxId) -> Option<i64> {
        self.tx_catalogs.get(&tx_id)?.xact_start_micros
    }

    /// v7.40.12 — must this connection's transaction WAIT before taking
    /// its first snapshot?
    ///
    /// `SERIALIZABLE READ ONLY DEFERRABLE` asks for a snapshot it can run
    /// against without ever hitting a serialization failure, and without
    /// causing one. PG gets that by waiting until no concurrent
    /// SERIALIZABLE read-write transaction is in flight. Measured on
    /// PG 18.6 with the same script on both engines: with a serializable
    /// writer open, the reader's first `SELECT` took 2,996 ms with
    /// DEFERRABLE and 0.9 ms with NOT DEFERRABLE, and the `BEGIN` itself
    /// was instant in both — the wait is at the first snapshot, not at
    /// BEGIN.
    ///
    /// Answering needs each transaction's OWN modes, not the session
    /// copies: the writer is on another connection. That is why
    /// `TxState` carries them.
    ///
    /// The caller must NOT hold anything while it waits; see
    /// [`EngineError::DeferrableWouldBlock`].
    #[must_use]
    pub fn deferrable_must_wait(&self, tx_id: TxId) -> bool {
        use spg_sql::ast::IsolationLevel::Serializable;
        let Some(me) = self.tx_catalogs.get(&tx_id) else {
            return false;
        };
        if !(me.deferrable && me.read_only && me.isolation == Serializable) {
            return false;
        }
        // Only before the first snapshot. Once this transaction has one,
        // deferring is meaningless -- and PG stops waiting too.
        if me.stmts_run > 0 {
            return false;
        }
        self.shared
            .open_txs
            .lock()
            .iter()
            .any(|(id, st)| *id != tx_id && st.serializable_rw)
    }

    /// v7.40.12 — the host is about to run a multi-statement script and
    /// has just opened a transaction to wrap it. A `BEGIN` inside that
    /// wrap must not warn, because PG does not warn inside its own
    /// implicit block. See `opened_implicitly`.
    pub fn mark_tx_implicit(&mut self, tx_id: TxId) {
        if let Some(st) = self.tx_catalogs.get_mut(&tx_id) {
            st.opened_implicitly = true;
        }
    }

    /// Whether THIS connection's open transaction is the host's script
    /// wrap rather than one the client asked for.
    #[must_use]
    pub fn current_tx_is_implicit(&self) -> bool {
        self.current_tx
            .and_then(|tx| self.tx_catalogs.get(&tx))
            .is_some_and(|st| st.opened_implicitly)
    }

    /// v7.37 (round 828) — the user store THIS session should read:
    /// its transaction's role shadow when one exists, the committed
    /// store otherwise. The auth path and other sessions read
    /// `self.world.users` directly on purpose — an uncommitted role must not
    /// be visible to them, let alone able to log in.
    pub(crate) fn effective_users(&self) -> &crate::users::UserStore {
        if let Some(tx) = self.current_tx
            && let Some(state) = self.tx_catalogs.get(&tx)
            && let Some(shadow) = &state.users
        {
            return shadow;
        }
        &self.world.users
    }

    /// v7.37 (round 828) — the store role DDL writes to: the TX's role
    /// shadow (created from the committed store on first use) inside a
    /// transaction, the committed store in autocommit. Every mutation
    /// of roles or memberships goes through here, so `BEGIN; CREATE
    /// ROLE r; ROLLBACK` leaves nothing behind — the shadow drops with
    /// the TxState — and COMMIT installs the shadow wholesale.
    pub(crate) fn role_ddl_users_mut(&mut self) -> &mut crate::users::UserStore {
        let tx_slot = self
            .current_tx
            .filter(|tx| self.tx_catalogs.contains_key(tx));
        match tx_slot {
            Some(tx) => {
                if self
                    .tx_catalogs
                    .get(&tx)
                    .is_some_and(|state| state.users.is_none())
                {
                    let committed = (*self.world.users).clone();
                    let start = self.world.users.clone();
                    if let Some(state) = self.tx_catalogs.get_mut(&tx) {
                        state.users = Some(committed);
                        state.users_start = Some(start);
                    }
                }
                self.tx_catalogs
                    .get_mut(&tx)
                    .and_then(|state| state.users.as_mut())
                    .expect("role shadow ensured just above for an open tx slot")
            }
            None => alloc::sync::Arc::make_mut(&mut self.world.users),
        }
    }

    /// v4.41.1 allocate a fresh TX handle. Used by spg-server dispatch
    /// to scope each implicit-wrap BEGIN..stmt..COMMIT to its own slot
    /// in `tx_catalogs`. v4.42 — the commit-barrier leader allocates
    /// one of these per task in its group, runs `BEGIN`+sql+`COMMIT`
    /// sequentially under a single `engine.write()` so each task's
    /// mutations accumulate into shared state, then either keeps the
    /// accumulated state (fsync OK) or restores the pre-image via
    /// `replace_catalog` (fsync err).
    pub fn alloc_tx_id(&mut self) -> TxId {
        TxId(self.shared.alloc_tx_id())
    }

    /// v4.42 — atomically replace the live catalog. Used by the
    /// commit-barrier leader to roll back a group whose batched
    /// fsync failed: the leader snapshots `engine.catalog().clone()`
    /// (O(1) Arc bump after the v4.39/v4.40 persistent migration)
    /// at group start, sequentially applies each task's BEGIN+sql+
    /// COMMIT under the same write lock to accumulate mutations
    /// into shared state, batches the WAL bytes, fsyncs once, and
    /// on failure calls this with the pre-image to undo every
    /// task in the group at once.
    ///
    /// **Does NOT touch `tx_catalogs` / `current_tx`.** Any
    /// explicit-TX slot from a concurrent client (created via the
    /// legacy `IMPLICIT_TX`-less dispatch path or via the future
    /// MVCC-readers v5+ work) has its own snapshot baked into the
    /// slot — restoring `self.world.catalog` to the pre-image leaves
    /// those slots untouched, exactly as they were when the leader
    /// took the lock. The leader's own implicit-TX slots are all
    /// already discarded (`exec_commit` removed them as each
    /// task's COMMIT ran) by the time this is reached.
    pub fn replace_catalog(&mut self, catalog: Catalog) {
        self.world.catalog = Self::shared(catalog);
    }

    /// 9.2.0 — the catalog every session of this engine shares resolves
    /// names by the calling thread's session; see `session_scope`.
    fn shared(mut catalog: Catalog) -> Catalog {
        catalog.follow_thread_names(true);
        catalog
    }

    /// v6.7.0 — public shim around `Catalog::freeze_oldest_to_cold`
    /// so tests + the spg-server freezer can drive a freeze without
    /// reaching into the private `active_catalog_mut`. v6.7.4
    /// parallel freezer will build on this surface.
    ///
    /// Marks the table's cached `cold_row_count` stale because the
    /// freeze added cold locators that ANALYZE hasn't yet refreshed.
    pub fn freeze_oldest_to_cold(
        &mut self,
        table_name: &str,
        index_name: &str,
        max_rows: usize,
    ) -> Result<spg_storage::FreezeReport, EngineError> {
        let report = self
            .active_catalog_mut()
            .freeze_oldest_to_cold(table_name, index_name, max_rows)
            .map_err(EngineError::Storage)?;
        if let Some(t) = self.active_catalog_mut().get_mut(table_name) {
            t.mark_cold_row_count_stale();
        }
        Ok(report)
    }

    /// v6.7.5 — public shim used by the spg-server follower's
    /// segment-forwarding receiver. Registers a cold-tier segment
    /// at a specific id (the master's id, as transmitted on the
    /// wire) so the follower's BTree-Cold locators stay byte-
    /// identical with the master's. Wraps
    /// `Catalog::load_segment_bytes_at` under the standard
    /// clone-mutate-replace pattern.
    ///
    /// Returns `Ok(())` on success **and** on the "slot already
    /// occupied" case — a follower mid-reconnect may receive a
    /// segment chunk for a segment_id it already has on disk
    /// (forwarded last session); the caller should treat that
    /// path as a no-op rather than a fatal error.
    pub fn receive_cold_segment(
        &mut self,
        segment_id: u32,
        bytes: Vec<u8>,
    ) -> Result<(), EngineError> {
        let mut new_cat = self.world.catalog.clone();
        match new_cat.load_segment_bytes_at(segment_id, bytes) {
            Ok(()) => {
                self.replace_catalog(new_cat);
                Ok(())
            }
            Err(StorageError::Corrupt(msg)) if msg.contains("already occupied") => Ok(()),
            Err(e) => Err(EngineError::Storage(e)),
        }
    }

    /// v7.39 (round 598) — mutable access to the base catalog, for the
    /// recursive-CTE loop.
    ///
    /// It built a whole `Engine` per iteration to hold the working set:
    /// `Engine::restore` initialises 82 fields, and a counting allocator put
    /// the loop at 63 allocations and 104 kB PER ITERATION — 1 GB for a
    /// 10,000-row recursive CTE, none of it dependent on how much else was
    /// in the catalog. One engine, whose CTE table is refilled each round,
    /// needs this.
    pub(crate) fn base_catalog_mut(&mut self) -> &mut Catalog {
        &mut self.world.catalog
    }

    /// v7.38.18 (S1) — the collation this database was created with.
    pub fn database_collation(&self) -> &str {
        self.active_catalog().db_collation()
    }

    /// Record the collation this database is created with, once.
    ///
    /// The host calls this before the first table exists, from its
    /// environment — `LC_ALL`, then `LC_COLLATE`, then `LANG`, the order
    /// `initdb` reads them in. An existing database keeps what it was
    /// created with and this answers `Ok(false)`; asking for a DIFFERENT
    /// collation on a database that already has tables is an error, the
    /// same one PostgreSQL gives, because every index key in it was
    /// built under the collation it has.
    ///
    /// # Errors
    /// When the database already has a different collation in force.
    pub fn set_database_collation(&mut self, name: &str) -> Result<bool, EngineError> {
        // v7.38.18 (G2) — a name PostgreSQL does not have is not a
        // collation. Before this, ICU's fallback to root made `zz_ZZ` a
        // perfectly acceptable database collation.
        if !crate::collate::is_known(name) {
            return Err(crate::collate::unknown_collation_error(
                name,
                self.sess().speaks_mysql,
            ));
        }
        if !crate::collate::is_supported(name) {
            return Err(EngineError::Unsupported(alloc::format!(
                "collation {name:?} is not one this build can perform; \
                 a database created under it could not be read back"
            )));
        }
        let changed = self
            .world
            .catalog
            .set_db_collation(name)
            .map_err(EngineError::Storage)?;
        Ok(changed)
    }

    /// `CREATE DATABASE … LC_COLLATE 'x'` — the SQL path, as opposed to
    /// [`Self::set_database_collation`]'s host-environment one.
    ///
    /// Returns whether it took effect. A `false` means a table already
    /// exists, and the caller warns; see
    /// [`Catalog::declare_db_collation`] for why that is not an error.
    ///
    /// # Errors
    /// When the name is not a collation PostgreSQL has, or is one this
    /// build cannot perform — the same two refusals as the other path.
    pub fn declare_database_collation(&mut self, name: &str) -> Result<bool, EngineError> {
        if !crate::collate::is_known(name) {
            return Err(crate::collate::unknown_collation_error(
                name,
                self.sess().speaks_mysql,
            ));
        }
        if !crate::collate::is_supported(name) {
            return Err(EngineError::Unsupported(alloc::format!(
                "collation {name:?} is not one this build can perform; \
                 a database created under it could not be read back"
            )));
        }
        Ok(self.world.catalog.declare_db_collation(name))
    }

    /// 9.0.3 — the catalog `tx_id`'s statements see: its transaction's
    /// shadow while one is open, the committed catalog otherwise. For work
    /// a host drives BETWEEN statements — a COPY whose rows it stores —
    /// when `current_tx` names nobody. `active_catalog` there answered from
    /// the committed catalog, so a table created earlier in the same
    /// transaction did not exist: `psql -1` restored no COPY at all.
    pub(crate) fn catalog_of_tx(&self, tx_id: TxId) -> &Catalog {
        // 9.2.0 (N4) — an in-place transaction's tables are the committed
        // ones (see `active_catalog`).
        match self.tx_catalogs.get(&tx_id) {
            Some(s) if !s.in_place => &s.catalog,
            _ => &self.world.catalog,
        }
    }

    pub(crate) fn active_catalog(&self) -> &Catalog {
        match self.current_tx {
            // 9.2.0 (N4) — an in-place transaction reads the committed
            // database; its own rows there carry its versions.
            Some(t) => match self.tx_catalogs.get(&t) {
                Some(s) if !s.in_place => &s.catalog,
                _ => &self.world.catalog,
            },
            None => &self.world.catalog,
        }
    }

    fn active_catalog_mut(&mut self) -> &mut Catalog {
        let tx = self.current_tx;
        match tx {
            Some(t) => match self.tx_catalogs.get_mut(&t) {
                Some(s) if !s.in_place => {
                    // v7.39 (round 494) — see `TxState::shadow_dirty`.
                    s.shadow_dirty = true;
                    &mut s.catalog
                }
                _ => &mut self.world.catalog,
            },
            None => &mut self.world.catalog,
        }
    }

    /// v7.34 (crash-recovery P0 #2) — turn row-level redo capture on/off.
    /// The embedding layer enables it when persistence is on so each
    /// mutating `execute` records the physical [`RowChange`]s it applied
    /// (drained via [`Engine::take_redo`]). Off = zero capture overhead.
    pub fn set_redo_capture(&mut self, on: bool) {
        self.redo_capture = on;
    }

    /// v7.39 (round 735, S14/B3) — record that `table`'s rows (or shape)
    /// changed. Cheap (one BTreeMap bump), called from every write entry;
    /// the materialized-view refresh watermark reads it.
    /// v7.39 (round 736) — per-view buffered-delta ceiling. Past this,
    /// the view's next REFRESH is a full one (the buffer is the
    /// optimisation, not the truth).
    pub(crate) const MATVIEW_DELTA_CEILING: usize = 65_536;

    /// v7.39 (round 736) — fan the drained redo out to every
    /// maintainable view whose base table it touches.
    pub(crate) fn fan_out_matview_deltas(&mut self, drained: &[RowChange]) {
        if self.world.matview_maintainable.is_empty() {
            return;
        }
        for ch in drained {
            let t = ch.table_name().to_ascii_lowercase();
            let hit: Vec<String> = self
                .world
                .matview_maintainable
                .iter()
                .filter(|(_, base)| **base == t)
                .map(|(mv, _)| mv.clone())
                .collect();
            for mv in hit {
                if self.world.matview_delta_overflow.contains(&mv) {
                    continue;
                }
                let buf = self.world.matview_delta_buf.entry(mv.clone()).or_default();
                if buf.len() >= Self::MATVIEW_DELTA_CEILING {
                    self.world.matview_delta_overflow.insert(mv.clone());
                    self.world.matview_delta_buf.remove(&mv);
                } else {
                    buf.push(ch.clone());
                    MATVIEW_FANOUT_BUFFERED.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                }
            }
        }
    }

    pub(crate) fn bump_table_change(&mut self, table: &str) {
        let k = table.to_ascii_lowercase();
        *self.shared.table_change_seq.lock().entry(k).or_insert(0) += 1;
    }

    /// v7.37.8 — read accessor for tests / observability. The
    /// embedding layer flips this on once per `open_path` (after
    /// replay completes) when `SPG_WAL_ROW_REDO` is enabled (now
    /// default in v7.37.8). A consumer that wants to verify the
    /// post-upgrade contract ("writes go to V5 ROW_REDO by default")
    /// reads this through `Database::engine_redo_capture()` instead
    /// of inspecting WAL bytes (which the auto-checkpoint truncates
    /// on `Drop`).
    pub fn redo_capture_enabled(&self) -> bool {
        self.redo_capture
    }

    /// v7.38 轴 4 — currently-selected SQL isolation level. Default
    /// `ReadCommitted` after construction; updated by
    /// `SET TRANSACTION ISOLATION LEVEL …`. Read by
    /// `SHOW transaction_isolation` and any future MVCC/SSI gate.
    pub fn current_isolation_level(&self) -> spg_sql::ast::IsolationLevel {
        // v7.39 — `current_tx` is the session's SLOT, which a connected
        // session always has; it is not the witness for "a transaction
        // block is open". `tx_catalogs` is. Using the slot made this
        // report the block's level forever, so the first version of this
        // fix answered `read committed` for a MySQL session that should
        // default to REPEATABLE READ — the pin caught it.
        if self
            .current_tx
            .is_some_and(|id| self.tx_catalogs.contains_key(&id))
        {
            self.sess().current_isolation_level
        } else {
            // v7.39 — outside a transaction PG reports the DEFAULT, and
            // the default is a setting, not a constant. Measured on PG
            // 18.6: after `SET default_transaction_isolation =
            // 'repeatable read'`, both `SHOW transaction_isolation` and
            // the next transaction report `repeatable read`.
            self.default_isolation_level()
        }
    }

    /// v7.39 — the level a transaction gets when it does not name one,
    /// and the level the session returns to when one ends. This used to
    /// be the constant `ReadCommitted`, written out at four separate
    /// sites, and two things were wrong with that.
    ///
    /// First, `SET default_transaction_isolation = 'repeatable read'`
    /// did nothing. SPG accepted it and read it back — so a connection
    /// pool or ORM that sets it at connect time was told it had the
    /// level it asked for — while every transaction still ran read
    /// committed. The engine HAS repeatable read (measured against PG
    /// 18.6: a concurrent commit is invisible to an open RR transaction
    /// and visible to a READ COMMITTED one); the setting simply never
    /// reached it. Reporting a guarantee the session does not hold is
    /// the worst shape this defect can take, because the client's whole
    /// reason for asking is to decide what it may assume.
    ///
    /// Second, the MySQL dialect inherited PG's default. MySQL 9.7.2
    /// defaults to REPEATABLE READ (measured: a fresh connection
    /// answers `REPEATABLE-READ`), so a MySQL application that relies
    /// on its own engine's default was silently given a weaker one.
    /// v7.39 — whether a transaction that does not say defaults to
    /// read-only. Measured on PG 18.6: `SET default_transaction_read_only
    /// = on` makes the next plain `BEGIN` refuse writes, exactly as
    /// `BEGIN READ ONLY` does. SPG had the GUC in its inventory and no
    /// enforcement anywhere, so a session could set it, read it back, and
    /// be told it held a guarantee nothing was keeping.
    #[must_use]
    pub fn default_read_only(&self) -> bool {
        self.sess()
            .session_params
            .get("default_transaction_read_only")
            .is_some_and(|v| matches!(v.as_str(), "on" | "true" | "1" | "yes"))
    }

    /// v7.39 — what `transaction_read_only` reports: the open
    /// transaction's mode inside a block, the session default outside
    /// one. Same shape as `current_isolation_level`, and for the same
    /// reason — the witness for "a block is open" is `tx_catalogs`, not
    /// the session slot, which a connected session always holds.
    /// v7.40.11 — the key THIS statement put in an AUTO_INCREMENT
    /// column, or 0. The MySQL wire's OK packet carries it and JDBC
    /// reads it back as `getGeneratedKeys()`; see the field for why it
    /// is not `LAST_INSERT_ID()`.
    #[must_use]
    pub fn statement_insert_id(&self) -> u64 {
        u64::try_from(
            self.statement_insert_id
                .load(core::sync::atomic::Ordering::Relaxed),
        )
        .unwrap_or(0)
    }

    /// v7.40.12 — the session default for DEFERRABLE, the sibling of
    /// [`Self::default_read_only`].
    #[must_use]
    pub fn default_deferrable(&self) -> bool {
        self.sess()
            .session_params
            .get("default_transaction_deferrable")
            .is_some_and(|v| matches!(v.as_str(), "on" | "true" | "1" | "yes"))
    }

    /// v7.40.12 — what `transaction_deferrable` reports: the open
    /// transaction's property inside a block, the session default
    /// outside one. Same witness as [`Self::transaction_read_only`].
    #[must_use]
    pub fn transaction_deferrable(&self) -> bool {
        if self
            .current_tx
            .is_some_and(|id| self.tx_catalogs.contains_key(&id))
        {
            self.sess().current_tx_deferrable
        } else {
            self.default_deferrable()
        }
    }

    #[must_use]
    pub fn transaction_read_only(&self) -> bool {
        if self
            .current_tx
            .is_some_and(|id| self.tx_catalogs.contains_key(&id))
        {
            self.sess().current_tx_read_only
        } else {
            self.default_read_only()
        }
    }

    #[must_use]
    pub fn default_isolation_level(&self) -> spg_sql::ast::IsolationLevel {
        if let Some(v) = self
            .sess()
            .session_params
            .get("default_transaction_isolation")
            && let Some(level) = spg_sql::ast::IsolationLevel::from_pg_name(v)
        {
            return level;
        }
        if self.in_mysql_dialect() {
            spg_sql::ast::IsolationLevel::RepeatableRead
        } else {
            spg_sql::ast::IsolationLevel::ReadCommitted
        }
    }

    /// v7.34 — take the redo captured by the most recent successful
    /// mutating `execute` (empty when capture is off, the statement was a
    /// read, or it changed nothing). The embedding layer writes these to
    /// the WAL in place of the SQL text.
    pub fn take_redo(&mut self) -> Vec<RowChange> {
        core::mem::take(&mut self.last_redo)
    }

    /// v7.34 (crash-recovery P0 #2) — replay a row-level redo log onto the
    /// committed catalog (the row-level WAL recovery primitive: apply the
    /// captured physical changes from a checkpoint baseline, in place of
    /// re-executing the SQL). Trusts the log — no uniqueness/FK/parse.
    pub fn apply_redo(&mut self, changes: &[RowChange]) -> Result<(), EngineError> {
        self.world
            .catalog
            .apply_redo(changes)
            .map_err(EngineError::Storage)
    }

    /// Read-only execute path. Succeeds for `SELECT` / `SHOW TABLES`
    /// / `SHOW COLUMNS`; returns `EngineError::WriteRequired` for
    /// every other statement, so the caller can fall through to the
    /// `&mut self` `execute` path under a write lock. Engine state is
    /// not mutated even on the success path (`rewrite_clock_calls`
    /// and `resolve_order_by_position` both mutate the locally-owned
    /// AST, not `self`).
    ///
    /// v4.2: cap result-set size. Applied after the executor
    /// materialises rows but before they leave the engine — wrapping
    /// every Rows-returning exec_* function would scatter the check.
    ///
    /// v7.31 (memory campaign, bucket A) — the same choke point now
    /// also enforces the BYTE budget on the final result set, so
    /// single-table and aggregate paths (which don't route through
    /// the join materialiser's incremental accounting) still cannot
    /// hand the host an unbounded result. Intermediate single-table
    /// clones are the 7.31.x follow-up (design doc, bucket A).
    fn enforce_row_limit(
        &self,
        result: Result<QueryResult, EngineError>,
    ) -> Result<QueryResult, EngineError> {
        if let Ok(QueryResult::Rows { rows, .. }) = &result {
            if let Some(cap) = self.max_query_rows
                && rows.len() > cap
            {
                return Err(EngineError::RowLimitExceeded(cap));
            }
            if let Some(byte_cap) = self.max_query_bytes
                && approx_rows_bytes(rows) > byte_cap
            {
                return Err(EngineError::QueryBytesExceeded(byte_cap));
            }
        }
        result
    }
}

/// v7.31 (memory campaign — ceiling-first / never-die, design v1) —
/// per-table slice of the engine's resident-memory accounting.
/// `hot_encoded_bytes` is the storage layer's maintained meter (what
/// the rows encode to); `approx_resident_bytes` is what they COST in
/// RAM (per-cell enum slots + heap payloads via `approx_row_bytes`)
/// — the gap between the two is the representation multiplier the
/// round-26 report measured at ~11× end-to-end.
#[derive(Debug, Clone)]
pub struct TableMemoryStats {
    pub name: String,
    pub hot_rows: u64,
    /// Cached cold-row count (refreshed by ANALYZE — see
    /// `Table::cold_row_count`'s staleness contract).
    pub cold_rows: u64,
    pub hot_encoded_bytes: u64,
    pub approx_resident_bytes: u64,
    pub index_count: u64,
    /// v7.31 C2 — sum of `IndexKind::approx_resident_bytes()` over the
    /// table's indices: every variant (BTree / NSW / BRIN / GIN family)
    /// walks its own structure, so the GIN posting lists and NSW layer
    /// adjacency that dominate text/vector tables are counted honestly
    /// instead of the old flat-token estimate.
    pub approx_index_bytes: u64,
}

/// v7.31 — whole-engine memory snapshot: the polling form of the
/// round-26 ask-4 watermark signal. Hosts compare
/// `total_approx_resident_bytes` (+ their own WAL/file accounting)
/// against their deployment ceiling and shed/shrink before the
/// kernel does it for them.
#[derive(Debug, Clone)]
pub struct MemoryStats {
    pub tables: Vec<TableMemoryStats>,
    pub total_hot_encoded_bytes: u64,
    pub total_approx_resident_bytes: u64,
    pub total_approx_index_bytes: u64,
    /// The active per-query materialisation budget (bucket A), so a
    /// monitoring host sees ceiling and usage through one call.
    pub max_query_bytes: Option<usize>,
    /// v7.31 C2 — bucket D: live WAL bytes (active chunk + buffered,
    /// uncheckpointed). `None` from the engine itself — it has no WAL;
    /// the durable hosts (embed `Database`, server) fill it in from
    /// their own WAL accounting. `Some(0)` means "host has a WAL and
    /// it is empty"; `None` means "no WAL on this path" (in-memory).
    pub wal_bytes: Option<u64>,
}

/// v6.2.0 — true for engine-managed catalog tables that the bare
/// `ANALYZE` (no target) should skip. v6.2.0 has no internal
/// tables yet (publications / subscriptions / users / statistics
/// all live as engine fields, not catalog tables), so this is a
/// reserved future-proofing hook — every existing user table is
/// analysed.
const fn is_internal_table_name(_name: &str) -> bool {
    false
}

impl Engine {
    /// v7.38.18 (C12) — how many warnings the last warning-generating
    /// statement produced: `@@warning_count`, and what a wire shim
    /// reports in its OK packet.
    #[must_use]
    pub fn mysql_warning_count(&self) -> usize {
        self.sess().mysql_warnings.len()
    }

    /// The diagnostics area itself, for `SHOW WARNINGS`.
    #[must_use]
    pub fn mysql_warnings(&self) -> &[MysqlWarning] {
        &self.sess().mysql_warnings
    }
}

#[cfg(test)]
mod tests;
