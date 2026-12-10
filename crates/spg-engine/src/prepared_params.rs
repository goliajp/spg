//! An `EXECUTE` argument takes the type its `PREPARE` declared, as a
//! written cast would give it, less any type modifier: PostgreSQL keeps
//! `2.25` for a `numeric(5,1)` parameter.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{Row, Value};

use crate::{Engine, EngineError};

impl Engine {
    /// `v` as the declared type `ty`; `v` itself when `ty` does not read
    /// as a cast target.
    pub(crate) fn as_declared(
        &self,
        v: Value<'static>,
        ty: &str,
    ) -> Result<Value<'static>, EngineError> {
        let bare = without_modifier(ty);
        // a catalog key, which no text spells: a parameter type fixed with its schema
        let cast = if ty.contains(spg_sql::namespace::SEP) {
            Ok(Expr::Cast {
                expr: alloc::boxed::Box::new(Expr::Placeholder(1)),
                target: spg_sql::ast::CastTarget::Named(String::from(ty)),
            })
        } else {
            spg_sql::parser::parse_expression(&alloc::format!("$1::{bare}"))
        };
        let Ok(cast @ Expr::Cast { .. }) = cast else {
            return Ok(v);
        };
        let empty = alloc::vec::Vec::new();
        let one = [v];
        let mut ctx = self.ev_ctx(&empty, None);
        ctx.params = &one;
        crate::eval::eval_expr(&cast, &Row::new(alloc::vec::Vec::new()), &ctx)
            .map_err(EngineError::Eval)
    }

    /// The values of `EXECUTE`'s arguments `args`: each as the type `declared` gives it, an
    /// undeclared one as [`Self::as_inferred`] reads it.
    pub(crate) fn execute_arguments(
        &self,
        args: &[Expr],
        declared: &[String],
        body: &spg_sql::ast::Statement,
    ) -> Result<Vec<Value<'static>>, EngineError> {
        let empty: Vec<spg_storage::ColumnSchema> = Vec::new();
        let ctx = self.ev_ctx(&empty, None);
        let blank = Row::new(Vec::new());
        // the statement's parameter types, worked out once and only if an argument asks
        let mut inferred: Option<Vec<u32>> = None;
        let mut params = Vec::with_capacity(args.len());
        for (i, a) in args.iter().enumerate() {
            let v = crate::eval::eval_expr(a, &blank, &ctx).map_err(EngineError::Eval)?;
            params.push(match declared.get(i) {
                Some(ty) => self.as_declared(v, ty)?,
                None => self.as_inferred(v, body, i, &mut inferred)?,
            });
        }
        Ok(params)
    }

    /// The text of argument `i`, which no type was declared for, read as a timestamptz where
    /// `body` puts it beside one, as PostgreSQL infers the parameter's type: its offset is kept,
    /// which reading it as text beside the timestamp it is held as would drop. Any other
    /// undeclared argument stays as it is, and so does every one in a statement a release
    /// before 9.2.0 logged, which read them all as text. `inferred` keeps `body`'s parameter
    /// types once they are worked out.
    fn as_inferred(
        &self,
        v: Value<'static>,
        body: &spg_sql::ast::Statement,
        i: usize,
        inferred: &mut Option<Vec<u32>>,
    ) -> Result<Value<'static>, EngineError> {
        if !matches!(v, Value::Text(_)) || crate::replay_mode::older_release() {
            return Ok(v);
        }
        let types = inferred.get_or_insert_with(|| self.describe_prepared(body).0);
        if types.get(i) != Some(&1184) {
            return Ok(v);
        }
        self.as_declared(v, "timestamptz")
    }
}

/// The declared type name `ty` without its modifier: `varchar(3)` is `varchar`,
/// and `char(5)` is `bpchar`, since a bare `char` is `char(1)` and would cut
/// `'ab'` to `'a'` where PostgreSQL keeps the whole string.
pub(crate) fn without_modifier(ty: &str) -> String {
    let mut bare = String::new();
    let mut depth = 0u32;
    for c in ty.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            c if depth == 0 => bare.push(c),
            _ => {}
        }
    }
    let (base, dims) = bare.split_at(bare.find('[').unwrap_or(bare.len()));
    let words: alloc::vec::Vec<String> = base
        .split_whitespace()
        .map(str::to_ascii_lowercase)
        .collect();
    match words.join(" ").as_str() {
        "char" | "character" | "nchar" | "national char" | "national character" => {
            alloc::format!("bpchar{dims}")
        }
        _ => bare,
    }
}
