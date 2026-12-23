//! What a routine is declared with, and which word a `DROP` or a `GRANT`
//! of one used.

use alloc::string::String;
use alloc::vec::Vec;

use super::{ColumnTypeName, PlPgSqlBlock};

/// v7.12.4 — one positional argument to a `CREATE FUNCTION`.
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionArg {
    /// `IN` / `OUT` / `INOUT` mode. v7.12.4 only accepts `IN`
    /// (the default); `OUT` / `INOUT` parse but the executor
    /// refuses them.
    pub mode: FunctionArgMode,
    /// Optional arg name. Trigger functions traditionally don't
    /// name their args (they read NEW/OLD instead), so `None` is
    /// the common case.
    pub name: Option<String>,
    /// Declared type, normalised to the SPG `DataType` mapping
    /// where one exists. Unknown / extension types parse as a
    /// raw string under [`FunctionArgType::Raw`].
    pub ty: FunctionArgType,
    /// `DEFAULT expr` (or `= expr`): the value a call that leaves the
    /// argument out passes.
    pub default: Option<super::Expr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FunctionArgMode {
    In,
    Out,
    InOut,
    /// 9.2.0 — `VARIADIC`: the last input, an array the call's trailing
    /// arguments are gathered into
    Variadic,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FunctionArgType {
    Typed(ColumnTypeName),
    /// Unknown / extension types — kept as the parser-side raw
    /// identifier so error messages can name them precisely.
    Raw(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum FunctionReturn {
    /// `RETURNS TRIGGER` — the row-level trigger function shape.
    /// v7.12.4 ships exactly this for execution.
    Trigger,
    /// `RETURNS VOID`. Parses; executor rejects in v7.12.4 unless
    /// the function is unused (since v7.12.4 doesn't ship scalar
    /// function invocation).
    Void,
    /// `RETURNS <type>` for any concrete data type. Reserved for
    /// v7.12.5+'s scalar UDF surface.
    Type(ColumnTypeName),
    /// `RETURNS <ident>` for types SPG doesn't know — extension
    /// types, RETURNS SETOF rows, RETURNS TABLE(...), etc.
    Other(String),
    /// `CREATE PROCEDURE`: nothing is returned, and only `CALL` runs it.
    Procedure,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FunctionBody {
    /// v7.12.4 — parsed PL/pgSQL `BEGIN … END` block. The
    /// trigger-function executor walks this directly without
    /// re-parsing.
    ///
    /// 9.0.0 — and the SOURCE TEXT beside it. `pg_proc.prosrc` is the
    /// text between the dollar quotes on PostgreSQL, verbatim; SPG
    /// stored a re-render of the parsed block, so a body with a comment
    /// and `RETURN x + 1;` came back as `BEGIN\n  RETURN (x + 1);\nEND`
    /// — comment gone, parens added, the surrounding newlines gone. A
    /// `LANGUAGE sql` body was already stored verbatim, so the two
    /// languages disagreed about what `prosrc` is.
    PlPgSql { block: PlPgSqlBlock, src: String },
    /// Raw source text — parser couldn't (or didn't try to)
    /// structure-parse the body. Used for `LANGUAGE sql`
    /// functions and any PL/pgSQL body that contains v7.12.5+
    /// features the v7.12.4 parser doesn't yet recognise. The
    /// executor returns an unsupported error when invoked.
    Raw(String),
}

/// One clause of `CREATE FUNCTION` or `ALTER FUNCTION` that sets an
/// attribute or a parameter the body runs with.
#[derive(Debug, Clone, PartialEq)]
pub enum RoutineAction {
    Volatility(super::FunctionVolatility),
    /// `STRICT` / `RETURNS NULL ON NULL INPUT`, or `CALLED ON NULL INPUT`
    Strict(bool),
    SecurityDefiner(bool),
    Leakproof(bool),
    Parallel(super::FunctionParallel),
    Cost(f64),
    Rows(f64),
    /// `SET p = v`; `None` for `SET p TO DEFAULT` and `RESET p`
    Set(String, Option<String>),
    /// `SET p FROM CURRENT`: the session's value when the statement runs
    SetFromCurrent(String),
    ResetAll,
}

impl RoutineAction {
    /// Apply an attribute to `attrs`; a parameter setting is kept in
    /// `settings`, in the order written.
    pub fn apply(self, attrs: &mut super::FunctionAttrs, settings: &mut Vec<RoutineAction>) {
        match self {
            Self::Volatility(v) => attrs.volatility = v,
            Self::Strict(b) => attrs.strict = b,
            Self::SecurityDefiner(b) => attrs.security_definer = b,
            Self::Leakproof(b) => attrs.leakproof = b,
            Self::Parallel(p) => attrs.parallel = p,
            Self::Cost(n) => attrs.cost = Some(n),
            Self::Rows(n) => attrs.rows = Some(n),
            s @ (Self::Set(..) | Self::SetFromCurrent(_) | Self::ResetAll) => settings.push(s),
        }
    }
}

/// 9.2.0 — which word a `DROP` of a routine used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoutineKind {
    Function,
    Procedure,
    Routine,
}

/// `FUNCTION f(int), g` as a GRANT names its routines, under the word it wrote.
pub(crate) fn grant_target(kind: RoutineKind, names: &[(String, Option<Vec<String>>)]) -> String {
    let word = match kind {
        RoutineKind::Function => "FUNCTION",
        RoutineKind::Procedure => "PROCEDURE",
        RoutineKind::Routine => "ROUTINE",
    };
    let names: Vec<String> = (names.iter())
        .map(|(name, args)| match args {
            Some(a) => alloc::format!("{}({})", super::quote_ident(name), a.join(", ")),
            None => super::quote_ident(name),
        })
        .collect();
    alloc::format!("{word} {}", names.join(", "))
}

/// A called function's name as SQL writes it: a written schema is kept, as
/// `schema.name`; a bare name as it was, but `position` in quotes, which
/// bare is SQL's own `POSITION(s IN t)`.
pub(crate) fn shown_call_name(name: &str) -> alloc::borrow::Cow<'_, str> {
    if crate::namespace::is_qualified(name) {
        // a cast target's modifier or array (`s.halfvec(3)`, `s.vector[]`)
        // stays outside the quoting
        let (schema, bare) = crate::namespace::split_key(name);
        if let Some(at) = bare.find(['(', '[']) {
            let (base, rest) = bare.split_at(at);
            let q = crate::keywords::quote;
            return alloc::borrow::Cow::Owned(alloc::format!("{}.{}{rest}", q(schema), q(base)));
        }
        alloc::borrow::Cow::Owned(super::quote_ident(name))
    } else if name.eq_ignore_ascii_case("position") {
        alloc::borrow::Cow::Owned(alloc::format!("\"{name}\""))
    } else {
        alloc::borrow::Cow::Borrowed(name)
    }
}
