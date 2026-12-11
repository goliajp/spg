//! A routine body read as it runs: PostgreSQL 18.6 parses a `LANGUAGE sql`
//! body when it calls it, so its bare type names resolve on the search path
//! of the call, not the one it was created under.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, FunctionDef};

/// Where a body's type names are read: in the calling session, whose
/// shadowed names are cached, or on a catalog's search path alone.
#[derive(Clone, Copy)]
pub(crate) enum Path<'a> {
    Session(&'a crate::Engine),
    Catalog(Option<&'a Catalog>),
    /// The names the caller's session shadows, read before the body runs.
    Types(&'a [(String, String)]),
}

impl<'a> Path<'a> {
    pub(crate) const NONE: Self = Self::Catalog(None);

    /// The session of `ctx`, else its catalog.
    pub(crate) fn of(ctx: &crate::eval::EvalContext<'a>) -> Self {
        ctx.engine.map_or(Self::Catalog(ctx.catalog), Self::Session)
    }

    /// The built-in type names this path shadows, whatever body reads them.
    pub(crate) fn types(self) -> Vec<(String, String)> {
        match self {
            Self::Session(e) => e.parse_types(),
            Self::Catalog(Some(cat)) => crate::ddl::clause_collation::body_types(cat),
            Self::Catalog(None) => Vec::new(),
            Self::Types(types) => types.to_vec(),
        }
    }
}

/// A `LANGUAGE sql` body's one statement, its bare type names read under
/// the search path of the call.
pub(crate) fn parse_body(
    body: &str,
    def: &FunctionDef,
    path: Path<'_>,
) -> Result<spg_sql::ast::Statement, spg_sql::parser::ParseError> {
    let types = body_types(def, path);
    spg_sql::parser::parse_stored_statement_reading(body, &types)
}

/// A PL/pgSQL body `body` of `def`, its bare type names read under the
/// search path of the call, as PostgreSQL 18.6 plans each statement when
/// it first runs it.
pub(crate) fn parse_plpgsql(
    body: &str,
    def: &FunctionDef,
    path: Path<'_>,
) -> Result<spg_sql::ast::PlPgSqlBlock, spg_sql::parser::ParseError> {
    spg_sql::parse_function_body_reading(body, &body_types(def, path))
}

/// The built-in type names the search path of the call shadows, for
/// `def`'s body; none for a body a release before 9.2.0 stored, which read
/// every bare built-in name as the built-in, nor for a SQL-standard body,
/// which CREATE bound, a shadowed name kept qualified.
pub(crate) fn body_types(def: &FunctionDef, path: Path<'_>) -> Vec<(String, String)> {
    // a maintenance operation's path, `pg_catalog, pg_temp`, shadows no built-in
    let read = !def.older_release
        && !def
            .body_form
            .is_some_and(spg_sql::ast::BodyForm::is_standard)
        && !crate::maintenance_path::maintaining();
    if read { path.types() } else { Vec::new() }
}
