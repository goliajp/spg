//! The large-object functions among the calls a statement makes row by
//! row. They change the catalog, which a value is computed without, so like
//! a body that writes they run before the statement reads their values:
//! once for each row, as on PostgreSQL 18.6, with its columns as arguments.

use alloc::string::String;

use spg_sql::ast::{Expr, SelectStatement};

use crate::{Engine, EngineError};

/// `name` as the large-object function it calls, if any: a bare name,
/// `pg_catalog.` having been read off it.
fn large_object_function(name: &str) -> Option<String> {
    let lc = name.to_ascii_lowercase();
    (crate::system_catalog::lo_procs::FUNCS.iter())
        .any(|f| f.1 == lc)
        .then_some(lc)
}

/// Whether `pg_catalog.` was written before a call's name.
pub(crate) fn written_catalog(syntax: spg_sql::ast::CallSyntax) -> bool {
    matches!(syntax, spg_sql::ast::CallSyntax::Catalog)
}

/// A large-object function's value as an expression: `lo_put`'s is void, a
/// call that answers one, and `lo_get` yields bytea, which the AST has no
/// literal for, so the hex text it folds to is cast back, or `length()`
/// answered 12 for five bytes.
pub(crate) fn large_object_value_expr(v: spg_storage::Value<'static>) -> Expr {
    if matches!(v, spg_storage::Value::Void) {
        return super::void_expr();
    }
    let bytes = matches!(v, spg_storage::Value::Bytes(_));
    let literal = Expr::Literal(crate::value_to_literal(v));
    if !bytes {
        return literal;
    }
    Expr::Cast {
        expr: alloc::boxed::Box::new(literal),
        target: spg_sql::ast::CastTarget::Bytea,
    }
}

/// Whether `text` calls a large-object function other than `lo_get`, which
/// reads in place wherever it is, a CHECK too.
pub(crate) fn names_writing(text: &str) -> bool {
    use spg_sql::lexer::Token;
    let Ok(tokens) = spg_sql::lexer::tokenize_stored(text) else {
        return false;
    };
    tokens.windows(2).any(|w| match w {
        [Token::Ident(f), Token::LParen] => large_object_function(f).is_some_and(|f| f != "lo_get"),
        _ => false,
    })
}

/// The value `v` of a call of `name` with `n` arguments as an expression of
/// the type it returns: an oid is no integer to `pg_typeof`.
pub(crate) fn typed_value_expr(name: &str, n: usize, v: spg_storage::Value<'static>) -> Expr {
    let e = large_object_value_expr(v);
    if returns(name, n) != Some("oid") {
        return e;
    }
    Expr::Cast {
        expr: alloc::boxed::Box::new(e),
        target: crate::eval::declared_return_cast_target("oid"),
    }
}

/// The type a call of the large-object function `name` with `n` arguments
/// returns.
pub(crate) fn returns(name: &str, n: usize) -> Option<&'static str> {
    let lc = name.to_ascii_lowercase();
    let f = (crate::system_catalog::lo_procs::FUNCS.iter())
        .find(|f| f.1 == lc && usize::try_from(f.3) == Ok(n))?;
    crate::conversions::regtype_oid_to_name(f.4)
}

/// The large-object call `n` on a row its filter dropped: never run, a NULL
/// of its type.
pub(crate) fn unrun(n: &Expr) -> Option<Expr> {
    let Expr::FunctionCall { name, args, .. } = n else {
        return None;
    };
    match returns(name, args.len())? {
        "void" => Some(super::void_expr()),
        ty => Some(Expr::Cast {
            expr: alloc::boxed::Box::new(Expr::Literal(spg_sql::ast::Literal::Null)),
            target: spg_sql::ast::CastTarget::Named(String::from(ty)),
        }),
    }
}

/// `lo_get` where the calls that write are not run before the statement,
/// in a correlated subquery for one: it only reads, so it is answered in
/// place, from the engine the evaluation runs on.
pub(crate) fn read_in_place(
    name: &str,
    syntax: spg_sql::ast::CallSyntax,
    args: &[Expr],
    row: &spg_storage::Row<'static>,
    ctx: &crate::eval::EvalContext<'_>,
) -> Result<Option<spg_storage::Value<'static>>, crate::eval::EvalError> {
    let Some(engine) = ctx.engine else {
        return Ok(None);
    };
    if !is_read_in_place(name, args.len())
        || !written_catalog(syntax) && !engine.active_catalog().functions_on_path(name).is_empty()
    {
        return Ok(None);
    }
    let mut ints = alloc::vec::Vec::with_capacity(args.len());
    for a in args {
        match crate::eval::eval_expr(a, row, ctx)? {
            spg_storage::Value::Null => return Ok(Some(spg_storage::Value::Null)),
            v => match int_of(&v) {
                Some(n) => ints.push(n),
                None => return Ok(None),
            },
        }
    }
    let range = (ints.len() == 3).then(|| (ints[1], ints[2]));
    (engine.large_object_bytes(ints[0], range))
        .map(Some)
        .map_err(crate::plpgsql::errors::engine_to_eval)
}

/// Whether a call of `name` with `n` arguments is one [`read_in_place`]
/// answers.
pub(crate) fn is_read_in_place(name: &str, n: usize) -> bool {
    name.eq_ignore_ascii_case("lo_get") && (n == 1 || n == 3)
}

/// An integer argument, a quoted number too, as pg_dump writes one.
pub(crate) fn int_of(v: &spg_storage::Value<'_>) -> Option<i64> {
    use spg_storage::Value;
    match v {
        Value::SmallInt(n) => Some(i64::from(*n)),
        Value::Int(n) => Some(i64::from(*n)),
        Value::BigInt(n) => Some(*n),
        Value::Text(t) => t.trim().parse().ok(),
        _ => None,
    }
}

impl Engine {
    /// Whether `n` calls a large-object function: `pg_catalog`'s written, or
    /// a bare name no user function answers to.
    pub(super) fn is_large_object_call(&self, n: &Expr) -> bool {
        let Expr::FunctionCall { name, syntax, .. } = n else {
            return false;
        };
        large_object_function(name).is_some()
            && (written_catalog(*syntax)
                || self.active_catalog().functions_on_path(name).is_empty())
    }

    /// Whether an expression of `exprs` calls one.
    pub(super) fn calls_large_objects<'e>(
        &self,
        exprs: impl IntoIterator<Item = &'e Expr>,
    ) -> bool {
        let mut found = false;
        for e in exprs {
            crate::describe::walk_expr(e, &mut |n| found |= self.is_large_object_call(n));
        }
        found
    }

    /// Whether `s` calls one anywhere.
    pub(super) fn select_calls_large_objects(&self, s: &SelectStatement) -> bool {
        let mut found = false;
        crate::describe::walk_select(s, &mut |n| found |= self.is_large_object_call(n));
        found
    }

    /// The large-object call `n`, its arguments values by now, as its value.
    pub(super) fn large_object_call_value(
        &mut self,
        n: &Expr,
    ) -> Result<Option<Expr>, EngineError> {
        let Expr::FunctionCall { name, args, .. } = n else {
            return Ok(None);
        };
        let Some(lc) = large_object_function(name) else {
            return Ok(None);
        };
        let v = self.eval_large_object_call(&lc, args)?;
        Ok(v.map(|v| typed_value_expr(&lc, args.len(), v)))
    }

    /// `oid`'s bytes as a read sees them: as the statement found them.
    fn large_object_as_read(&self, oid: u32) -> Option<alloc::vec::Vec<u8>> {
        crate::stmt_large_objects::as_found(oid, self.active_catalog())
    }

    /// Whether `oid` exists to a read (`as_found`) or to a write.
    pub(crate) fn large_object_visible(&self, oid: u32, as_found: bool) -> bool {
        if as_found {
            return self.large_object_as_read(oid).is_some();
        }
        self.active_catalog().large_object(oid).is_some()
    }

    /// `oid` is about to change: kept as it is for the statement's reads.
    pub(crate) fn large_object_changing(&self, oid: u32) {
        crate::stmt_large_objects::keep(self.active_catalog());
        crate::stmt_large_objects::mark(oid);
    }

    /// `lo_get(oid)`, or `lo_get(oid, offset, length)` with `range`.
    pub(crate) fn large_object_bytes(
        &self,
        oid: i64,
        range: Option<(i64, i64)>,
    ) -> Result<spg_storage::Value<'static>, EngineError> {
        let missing = || {
            crate::large_object_acl::refused(alloc::format!("large object {oid} does not exist"))
        };
        let key = u32::try_from(oid).map_err(|_| missing())?;
        self.require_large_object_privilege(key, spg_storage::priv_bits::SELECT)?;
        let all = self.large_object_as_read(key).ok_or_else(missing)?;
        let Some((off, len)) = range else {
            return Ok(spg_storage::Value::Bytes(all.into()));
        };
        let start = usize::try_from(off).unwrap_or(0).min(all.len());
        let end = start
            .saturating_add(usize::try_from(len).unwrap_or(0))
            .min(all.len());
        Ok(spg_storage::Value::Bytes(all[start..end].to_vec().into()))
    }
}
