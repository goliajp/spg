//! The pg_catalog views PostgreSQL 18.6 has that SPG answered "does not
//! exist" for. Each is a query over the catalogs SPG keeps: the columns it
//! can answer from them, and every other column at what a server with no
//! such activity reports (zero for a counter, NULL for the rest), in
//! PostgreSQL's order and types. A view of activity SPG never has, such as
//! asynchronous I/O, a WAL receiver or the progress of a base backup, is
//! empty.

mod shapes;
mod sources;
mod wait_events;

use shapes::SHAPES;
use sources::{RELATIONS, SOURCES, SYSTEM};

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Engine, QueryResult};

/// A column the source does not answer: a counter is zero and anything
/// else unknown.
fn absent(ty: &str) -> String {
    match ty {
        "bigint" | "double precision" | "numeric" | "smallint" => alloc::format!("0::{ty}"),
        "boolean" => String::from("false"),
        _ => alloc::format!("NULL::{ty}"),
    }
}

fn relations(kinds: &str, system: bool) -> String {
    let not = if system { "" } else { "NOT " };
    alloc::format!(
        "SELECT c.oid AS relid, n.nspname AS schemaname, c.relname {RELATIONS} \
         WHERE c.relkind IN ({kinds}) AND {not}{SYSTEM}"
    )
}

fn source(text: &str) -> String {
    let quote = |s: &str| s.replace('\'', "''");
    let extensions: Vec<String> = crate::system_catalog::INSTALLED_EXTENSIONS
        .iter()
        .map(|(n, v)| alloc::format!("SELECT '{}' AS name, '{}' AS version", quote(n), quote(v)))
        .collect();
    let events: Vec<String> = wait_events::events()
        .map(|(t, n, d)| alloc::format!("('{}', '{}', '{}')", quote(t), quote(n), quote(d)))
        .collect();
    let sys_indexes = alloc::format!(
        "SELECT c.oid AS relid, i.indexrelid, n.nspname AS schemaname, c.relname, \
         ci.relname AS indexrelname {RELATIONS} JOIN pg_index i ON i.indrelid = c.oid \
         JOIN pg_class ci ON ci.oid = i.indexrelid WHERE {SYSTEM}"
    );
    text.replace("{extensions}", &extensions.join(" UNION ALL "))
        .replace(
            "{wait_events}",
            &alloc::format!(
                "SELECT * FROM (VALUES {}) w(type, name, description)",
                events.join(", ")
            ),
        )
        .replace("{sys_tables}", &relations("'r', 't', 'm'", true))
        .replace("{sys_indexes}", &sys_indexes)
        .replace("{user_sequences}", &relations("'S'", false))
        .replace("{sys_sequences}", &relations("'S'", true))
}

/// The query `view` is answered by, in PostgreSQL's columns.
pub(crate) fn query(view: &str) -> Option<String> {
    let (_, _, shape) = SHAPES.iter().find(|(v, ..)| *v == view)?;
    let (_, given, text) = SOURCES.iter().find(|(v, ..)| *v == view)?;
    let given: Vec<&str> = given.split(',').filter(|c| !c.is_empty()).collect();
    let select: Vec<String> = shape
        .split(',')
        .map(|col| {
            let (name, ty) = col.split_once(':').unwrap_or((col, "text"));
            // a cast takes the one-word spelling
            let ty = match ty {
                "timestamp with time zone" => "timestamptz",
                "double precision" => "float8",
                other => other,
            };
            if given == ["*"] || given.contains(&name) {
                alloc::format!("s.\"{name}\"::{ty} AS \"{name}\"")
            } else {
                alloc::format!("{} AS \"{name}\"", absent(ty))
            }
        })
        .collect();
    let from = source(text);
    Some(alloc::format!(
        "SELECT {} FROM ({from}) s",
        select.join(", ")
    ))
}

/// The columns `view` has, as PostgreSQL defines them.
pub(crate) fn columns(view: &str) -> Option<Vec<spg_storage::ColumnSchema>> {
    let (_, _, shape) = SHAPES.iter().find(|(v, ..)| *v == view)?;
    let cols = shape.split(',').map(|col| {
        let (name, ty) = col.split_once(':').unwrap_or((col, "text"));
        let dt =
            crate::conversions::type_name_to_data_type(ty).unwrap_or(spg_storage::DataType::Text);
        spg_storage::ColumnSchema::new(name, dt, true)
    });
    Some(cols.collect())
}

impl Engine {
    pub(crate) fn exec_catalog_view(&self, view: &str) -> QueryResult {
        let sql = query(view).expect("a listed catalog view has a query");
        let Ok(spg_sql::ast::Statement::Select(stmt)) = spg_sql::parser::parse_statement(&sql)
        else {
            unreachable!("a catalog view's query parses: {sql}")
        };
        self.exec_select_cancel(&stmt, crate::CancelToken::none())
            .expect("a catalog view's query runs")
    }
}

macro_rules! view_fns {
    ($($f:ident = $name:literal),* $(,)?) => {
        $(fn $f(e: &Engine) -> QueryResult { e.exec_catalog_view($name) })*
        /// Each view with the function that answers it.
        pub(crate) static VIEW_FNS: &[(&str, fn(&Engine) -> QueryResult)] = &[$(($name, $f)),*];
    };
}

view_fns!(
    v0 = "pg_aios",
    v1 = "pg_available_extension_versions",
    v2 = "pg_available_extensions",
    v3 = "pg_backend_memory_contexts",
    v4 = "pg_config",
    v5 = "pg_cursors",
    v6 = "pg_stat_all_indexes",
    v7 = "pg_stat_all_tables",
    v8 = "pg_stat_database_conflicts",
    v9 = "pg_stat_gssapi",
    v10 = "pg_stat_progress_basebackup",
    v11 = "pg_stat_progress_cluster",
    v12 = "pg_stat_progress_copy",
    v13 = "pg_stat_recovery_prefetch",
    v14 = "pg_stat_replication_slots",
    v15 = "pg_stat_ssl",
    v16 = "pg_stat_subscription",
    v17 = "pg_stat_sys_indexes",
    v18 = "pg_stat_sys_tables",
    v19 = "pg_stat_wal_receiver",
    v20 = "pg_stat_xact_all_tables",
    v21 = "pg_stat_xact_sys_tables",
    v22 = "pg_stat_xact_user_functions",
    v23 = "pg_stat_xact_user_tables",
    v24 = "pg_statio_all_indexes",
    v25 = "pg_statio_all_sequences",
    v26 = "pg_statio_all_tables",
    v27 = "pg_statio_sys_indexes",
    v28 = "pg_statio_sys_sequences",
    v29 = "pg_statio_sys_tables",
    v30 = "pg_statio_user_indexes",
    v31 = "pg_statio_user_sequences",
    v32 = "pg_wait_events",
);
