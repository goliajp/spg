//! Casts made by `CREATE CAST`: kept by their source and target type,
//! listed in `pg_cast`, and used by an explicit cast of a value of the
//! source type, as PostgreSQL 18.6 uses them.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr};
use spg_storage::{CastDef, Value};

use crate::eval::{EvalContext, EvalError};
use crate::{Engine, EngineError, QueryResult};

/// A type name as a cast is kept under: a user type's key, a built-in
/// type's canonical name; `None` when it names no type.
pub(crate) fn type_key(cat: &spg_storage::Catalog, written: &str) -> Option<String> {
    if let Some(k) = cat.typename_key(&spg_sql::namespace::written_key_from_text(written)) {
        return Some(k);
    }
    let w = written.trim().trim_matches('"');
    let lower = w.to_ascii_lowercase();
    // an extension's type, which is built in, also as its schema names it
    let bare = spg_sql::namespace::relname(&lower);
    if crate::system_catalog::extension_types::extension_of(bare).is_some() {
        return Some(String::from(bare));
    }
    crate::conversions::regtype_canonical_name(&lower)
        .or_else(|| crate::system_catalog::builtin_type_oid(&lower).map(|_| lower))
}

/// A kept type name as PostgreSQL writes it in a message.
pub(crate) fn shown(cat: &spg_storage::Catalog, key: &str) -> String {
    match cat.stored_type_key(key) {
        Some(_) => crate::user_type_arrays::typeof_shown(cat, key),
        None => String::from(key),
    }
}

/// `from mood to integer`, as a dependency message names a cast.
pub(crate) fn cast_shown(cat: &spg_storage::Catalog, source: &str, target: &str) -> String {
    alloc::format!("from {} to {}", shown(cat, source), shown(cat, target))
}

/// Whether PostgreSQL has a cast of its own from `source` to `target`.
fn builtin_cast(cat: &spg_storage::Catalog, source: &str, target: &str) -> bool {
    let (s, t) = (type_oid(cat, source), type_oid(cat, target));
    crate::casts::CASTS
        .iter()
        .any(|(a, b, ..)| *a == s && *b == t)
}

pub(crate) fn type_oid(cat: &spg_storage::Catalog, key: &str) -> i64 {
    cat.oid_of(spg_storage::OidClass::Type, key)
        .map(i64::from)
        .or_else(|| crate::conversions::regtype_name_to_oid(key))
        .unwrap_or(0)
}

fn done(tag: &str) -> QueryResult {
    QueryResult::CommandOk {
        affected: 0,
        modified_catalog: !tag.is_empty(),
    }
}

impl Engine {
    fn cast_types(&self, source: &str, target: &str) -> Result<(String, String), EngineError> {
        let cat = self.active_catalog();
        let key = |w: &str| {
            type_key(cat, w).ok_or_else(|| {
                EngineError::Unsupported(alloc::format!("type \"{w}\" does not exist"))
            })
        };
        Ok((key(source)?, key(target)?))
    }

    pub(crate) fn exec_create_cast(
        &mut self,
        stmt: spg_sql::ast::CreateCastStatement,
    ) -> Result<QueryResult, EngineError> {
        let spg_sql::ast::CreateCastStatement {
            function,
            method,
            context,
            ..
        } = stmt;
        let (s, t) = self.cast_types(&stmt.source, &stmt.target)?;
        let cat = self.active_catalog();
        if cat.user_cast(&s, &t).is_some() || builtin_cast(cat, &s, &t) {
            return Err(EngineError::Unsupported(alloc::format!(
                "cast from type {} to type {} already exists",
                shown(cat, &s),
                shown(cat, &t)
            )));
        }
        if method == b'b' {
            let layout = |k: &str| {
                let (len, byval, align, _) =
                    crate::system_catalog::user_types::layout_of_oid(cat, type_oid(cat, k));
                (len, byval, align)
            };
            if layout(&s) != layout(&t) {
                return Err(EngineError::Unsupported(String::from(
                    "source and target data types are not physically compatible",
                )));
            }
        }
        let function = match function {
            Some((name, args)) => {
                let key = self.routine_key(&name, args.as_deref())?.ok_or_else(|| {
                    let sig = args.map_or_else(String::new, |a| a.join(", "));
                    EngineError::Unsupported(alloc::format!(
                        "function {}({sig}) does not exist",
                        spg_sql::namespace::display_key(&name)
                    ))
                })?;
                Some(key)
            }
            None => None,
        };
        self.active_catalog_mut().add_user_cast(
            &s,
            &t,
            CastDef {
                function,
                context,
                method,
            },
        );
        Ok(done("CREATE CAST"))
    }

    pub(crate) fn exec_drop_cast(
        &mut self,
        source: &str,
        target: &str,
        if_exists: bool,
    ) -> Result<QueryResult, EngineError> {
        let (s, t) = self.cast_types(source, target)?;
        let cat = self.active_catalog();
        if builtin_cast(cat, &s, &t) {
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot drop {} because it is required by the database system",
                cast_shown(cat, &s, &t).replacen("from", "cast from", 1)
            )));
        }
        if self.active_catalog_mut().drop_user_cast(&s, &t) {
            return Ok(done("DROP CAST"));
        }
        let cat = self.active_catalog();
        if if_exists {
            // the notice spells a type as the grammar read it: a keyword
            // type by its internal name (`pg_catalog.int4`)
            let read = crate::ddl::pg_signature_type_name;
            self.notice(alloc::format!(
                "cast from type {} to type {} does not exist, skipping",
                read(source),
                read(target)
            ));
            return Ok(done(""));
        }
        Err(EngineError::Unsupported(alloc::format!(
            "cast from type {} to type {} does not exist",
            shown(cat, &s),
            shown(cat, &t)
        )))
    }

    /// The user casts that call the function `key`, as `source`/`target`.
    pub(crate) fn casts_calling(&self, key: &str) -> Vec<(String, String)> {
        self.casts_where(|_, _, d| d.function.as_deref() == Some(key))
    }

    /// The user casts from or to the type `key`.
    pub(crate) fn casts_on_type(&self, key: &str) -> Vec<(String, String)> {
        self.casts_where(|s, t, _| s == key || t == key)
    }

    fn casts_where(
        &self,
        keep: impl Fn(&String, &String, &CastDef) -> bool,
    ) -> Vec<(String, String)> {
        let cat = self.active_catalog();
        let mut found: Vec<(String, String)> = cat
            .user_casts()
            .filter(|((s, t), d)| keep(s, t, d))
            .map(|((s, t), _)| (s.clone(), t.clone()))
            .collect();
        // in the order they were made
        found.sort_by_key(|(s, t)| {
            cat.oid_of(spg_storage::OidClass::Cast, &spg_storage::cast_key(s, t))
        });
        found
    }
}

/// `expr::target` by a user cast from `expr`'s type, when there is one.
pub(crate) fn apply(
    expr: &Expr,
    target: &CastTarget,
    v: &Value<'static>,
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let cat = ctx.catalog?;
    if cat.user_casts().next().is_none() && cat.enum_types().is_empty() {
        return None;
    }
    let s = crate::eval::user_type_key_of(expr, ctx.columns, cat)
        .and_then(|k| cat.stored_type_key(&k))?;
    let written = match target {
        CastTarget::Named(n) => n.clone(),
        other => alloc::format!("{other}"),
    };
    let t = type_key(cat, &written)?;
    let Some(def) = cat.user_cast(&s, &t) else {
        return refuse_enum(cat, &s, &t);
    };
    if matches!(v, Value::Null) {
        return Some(Ok(Value::Null));
    }
    Some(match (def.method, &def.function) {
        (b'f', Some(key)) => match cat.function_by_key(key) {
            Some(f) => crate::eval::functions::call_user_function(f, core::slice::from_ref(v), ctx),
            None => Err(EvalError::TypeMismatch {
                detail: alloc::format!("function {key} does not exist"),
            }),
        },
        // in/out: the value's text, read as the target type
        _ => crate::eval::cast::cast_value_ref_in(
            Value::text(crate::eval::value_to_text(v)),
            target,
            false,
        ),
    })
}

/// An enum casts only to a string type when no cast is made for it:
/// PostgreSQL's automatic conversion goes through text, and to nothing else.
fn refuse_enum(
    cat: &spg_storage::Catalog,
    source: &str,
    target: &str,
) -> Option<Result<Value<'static>, EvalError>> {
    const STRINGS: [i64; 5] = [18, 19, 25, 1042, 1043];
    let oid = crate::conversions::regtype_name_to_oid(target)?;
    if !cat.enum_types().contains_key(source) || STRINGS.contains(&oid) {
        return None;
    }
    Some(Err(EvalError::TypeMismatch {
        detail: alloc::format!(
            "cannot cast type {} to {}",
            shown(cat, source),
            shown(cat, target)
        ),
    }))
}

/// `pg_cast`'s rows for the user casts.
pub(crate) fn pg_cast_rows(cat: &spg_storage::Catalog) -> Vec<spg_storage::Row<'static>> {
    let type_oid = |k: &str| type_oid(cat, k);
    cat.user_casts()
        .map(|((s, t), d)| {
            let oid = cat
                .oid_of(spg_storage::OidClass::Cast, &spg_storage::cast_key(s, t))
                .map_or(0, i64::from);
            let func = d
                .function
                .as_deref()
                .and_then(|k| cat.oid_of(spg_storage::OidClass::Function, k))
                .map_or(0, i64::from);
            let ids = [oid, type_oid(s), type_oid(t), func].map(Value::BigInt);
            let codes = [d.context, d.method].map(Value::Char1);
            spg_storage::Row::new(ids.into_iter().chain(codes).collect())
        })
        .collect()
}
