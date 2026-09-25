//! Statement AST rewriting split out of `lib.rs` (lib.rs split 3):
//! `$N` placeholder substitution (substitute_placeholders /
//! walk_select_exprs_mut / substitute_select / substitute_expr and the
//! LIMIT/OFFSET placeholder resolvers), runtime-Value → AST-Literal
//! conversion (value_to_literal_expr / value_to_literal_expr_permissive
//! plus the timestamp / numeric rendering helpers used to make values
//! round-trip through `Literal`), and column-reference rewriting
//! (rewrite_column_in_source / rewrite_column_in_expr). Free functions;
//! the prepare/bind and view-expansion paths in the crate root and
//! `dml.rs` / `ddl.rs` drive them.

use alloc::string::{String, ToString};

use spg_sql::ast::{Expr, Literal, SelectItem, SelectStatement, Statement};
use spg_storage::Value;

use crate::EngineError;
use crate::eval::EvalError;

/// v4.10 helper: materialise a runtime `Value` back into an AST
/// `Expr::Literal` for the subquery-rewrite path. Supports the
/// types `Literal` can represent (Integer / Float / Text / Bool /
/// Null). Date / Timestamp / Numeric / Vector / Interval / JSON
/// would lose precision through Literal and aren't supported in
/// uncorrelated-subquery results; they error with a clear hint.
pub(crate) fn value_to_literal_expr(v: Value) -> Result<Expr, EngineError> {
    value_to_literal_expr_typed(v, None)
}

/// v7.39.12 — the same conversion, told what the subquery DECLARED.
///
/// A scalar subquery materialises through a literal expression, and the
/// arms below add an explicit cast wherever a `Value` cannot carry its
/// own identity — this file already records three of those: BIGINT
/// narrowing to integer, `CHAR(8)` truncating to one character, and
/// `BIT(n)` failing outright.
///
/// Four more, reported by sentori against 7.39.11, and the first is not
/// an introspection complaint:
///
/// ```text
///                                   PG 18                   SPG 7.39.11
///   pg_typeof over timestamptz   timestamp with time zone   WITHOUT
///   pg_typeof over jsonb         jsonb                      unknown
///   pg_typeof over text          text                       unknown
///   pg_typeof over bigint[]      bigint[]                   integer[]
/// ```
///
/// `SET TimeZone = 'Asia/Tokyo'; UPDATE iss SET first_seen = (SELECT
/// min(occurred_at) …)` then stores an instant nine hours from the one
/// PostgreSQL stores — the session's offset — because the assignment
/// coerces a `timestamp` rather than moving a `timestamptz`. Under UTC
/// both agree, which is why nothing had caught it: the published image
/// defaults to UTC and so do the official ones.
///
/// SPG carries no scalar `Value::Timestamptz` — the zone lives in the
/// column's declared type, not in the value — so the value alone cannot
/// preserve it. The declared type is what this parameter is for, and it
/// is used only where the value is genuinely ambiguous.
/// 8.0.2 — the declared type a CORRELATED scalar subquery hands to
/// [`value_to_literal_expr_typed`], which is every type except `text`.
///
/// §3.9 asked for the zone: `Value::Timestamp` is what both `timestamp`
/// and `timestamptz` hold, so without the declaration a correlated
/// subquery rendered `2026-01-01 00:00:00` and the re-parse read it as
/// a wall clock. `Value::Json` and the integer arrays are ambiguous the
/// same way. Those arms change what is RENDERED, and the correlated
/// path needs every one of them.
///
/// The `text` arm does not. A text value in a text column renders the
/// same either way; all `::text` adds is a static type CLAIM that
/// `check_branch_types` then reads. Passing it here widened a defect
/// that has nothing to do with subqueries:
///
/// ```text
///   CASE WHEN typrelid = 0 THEN ' '::"char"
///        ELSE (SELECT relkind FROM pg_class WHERE oid = typrelid) END
/// ```
///
/// which is pg_dump's, and which SPG answers
/// `CASE types text and "char" cannot be matched` — PostgreSQL's own
/// wording, correctly raised, about a type only SPG believes. PG's
/// `pg_class.relkind` is `"char"`; SPG's catalog declares it `text`,
/// along with 33 more columns PostgreSQL declares `"char"`. 8.0.1 had
/// that defect on the uncorrelated path and `pgdump-roundtrip` was
/// green because pg_dump's query is correlated.
///
/// Fixing the catalog is the real answer and it is three gaps deep, all
/// of them measured: `pg_type_oid` has no `Char1` arm, the type's name
/// is spelled two ways in this crate, and the parser drops the quotes
/// that separate PostgreSQL's `"char"` from `char` (which is
/// `bpchar(1)`). That is a minor's worth of work, not a patch's, and it
/// is filed with those measurements. What belongs in a patch is not
/// carrying a claim onto a second path while the claim is still wrong.
///
/// So `text` here keeps 8.0.1's behaviour exactly, and every arm §3.9
/// measured keeps the fix.
pub(crate) fn correlated_declared_type(
    declared: Option<spg_storage::DataType>,
) -> Option<spg_storage::DataType> {
    declared.filter(|d| !matches!(d, spg_storage::DataType::Text))
}

pub(crate) fn value_to_literal_expr_typed(
    v: Value,
    declared: Option<spg_storage::DataType>,
) -> Result<Expr, EngineError> {
    use spg_storage::DataType as D;
    // v7.39.13 — render through the COLUMN-AWARE renderer.
    //
    // `value_to_text` sees the value alone, and `Value::Timestamp` is
    // what both `timestamp` and `timestamptz` hold — so it wrote
    // `2026-01-01 00:00:00` with no offset. The re-parse on the other
    // side then read that as a wall clock in the session's zone and
    // subtracted the offset: under `Asia/Tokyo`, an instant assigned
    // through a scalar subquery moved nine hours. The cast this arm
    // adds was supposed to prevent exactly that and could not, because
    // `expr_names_an_instant` asks whether the TEXT carries an offset
    // and this text did not.
    let cast_to = |v: &Value, name: &str, dt: Option<spg_storage::DataType>| -> Expr {
        let text = match dt {
            Some(d) => crate::eval::values::value_to_text_typed(v, &d),
            None => crate::eval::value_to_text(v),
        };
        Expr::Cast {
            expr: alloc::boxed::Box::new(Expr::Literal(Literal::String(text))),
            target: spg_sql::ast::CastTarget::Named(alloc::string::String::from(name)),
        }
    };
    match (&v, declared) {
        // The zone. `Value::Timestamp` is what both types hold.
        (Value::Timestamp(_), Some(D::Timestamptz)) => {
            return Ok(cast_to(&v, "timestamptz", Some(D::Timestamptz)));
        }
        // `Value::Json` holds both spellings; `Value::Text` reaching a
        // JSON column is the same ambiguity from the other side.
        (Value::Json(_) | Value::Text(_), Some(D::Jsonb)) => return Ok(cast_to(&v, "jsonb", None)),
        (Value::Json(_) | Value::Text(_), Some(D::Json)) => return Ok(cast_to(&v, "json", None)),
        // A bare string literal is `unknown` until something types it.
        (Value::Text(_), Some(D::Text)) => return Ok(cast_to(&v, "text", None)),
        // An array of small integers rebuilds as `integer[]` unless the
        // declaration says otherwise.
        (
            Value::IntArray(_) | Value::SmallIntArray(_) | Value::BigIntArray(_),
            Some(D::BigIntArray),
        ) => {
            // `CastTarget::BigIntArray`, not a name: `int8[]` parses in
            // a written cast but is not a name the target lookup knows.
            return Ok(Expr::Cast {
                expr: alloc::boxed::Box::new(Expr::Literal(Literal::String(
                    crate::eval::value_to_text(&v),
                ))),
                target: spg_sql::ast::CastTarget::BigIntArray,
            });
        }
        // 9.0.0 — a NULL carries no type, and the subquery's does not
        // survive the round-trip through a literal. PostgreSQL's scalar
        // subquery node keeps the column's type whether or not a row
        // came back, so it answers `integer` here where SPG answered
        // `unknown` (sentori §3.9):
        //
        //   CREATE TABLE t(id int);
        //   SELECT pg_typeof((SELECT id FROM t WHERE id = 1));
        //
        // Writing the declaration into the expression keeps it, which
        // is what the arms above do for the types a value cannot carry.
        (Value::Null, Some(d)) => {
            // The name `pg_typeof` reports, which is the one the cast
            // has to reproduce. (`pg_data_type_text` is
            // information_schema's, where every array reads `ARRAY`.)
            let Some(name) = crate::eval::pg_typeof_name_for_datatype(d) else {
                return Ok(Expr::Literal(Literal::Null));
            };
            // An array is named `<element>[]` and its cast target is
            // `<element>_array`, which is the spelling the parser widens
            // `::integer[]` to.
            let cast_name = name.strip_suffix("[]").map_or_else(
                || alloc::string::String::from(name),
                |base| alloc::format!("{base}_array"),
            );
            // Only when the name reads back as the same type. A name the
            // cast cannot resolve would turn a NULL into an error, and
            // the comparison is on the NAME so a modifier does not
            // disqualify it: `numeric(8,2)` writes `numeric`, which is
            // what `pg_typeof` answers on PG too.
            let round_trips = crate::conversions::type_name_to_data_type(&cast_name)
                .and_then(crate::eval::pg_typeof_name_for_datatype)
                == Some(name);
            if round_trips {
                return Ok(Expr::Cast {
                    expr: alloc::boxed::Box::new(Expr::Literal(Literal::Null)),
                    target: spg_sql::ast::CastTarget::Named(cast_name),
                });
            }
        }
        _ => {}
    }
    let lit = match v {
        Value::Null => Literal::Null,
        // v7.39 (round 189) — a bare Literal::Integer re-types to INT
        // when the value fits i32, so a BIGINT / SMALLINT subquery
        // result silently narrowed through the literal round-trip
        // (`pg_typeof((SELECT count(*) …))` came back `integer`; PG:
        // `bigint`, and sqlx typed decodes break on the mismatch).
        // Wrap in an explicit cast so the re-evaluated expression
        // keeps the original type.
        Value::SmallInt(n) => {
            return Ok(Expr::Cast {
                expr: alloc::boxed::Box::new(Expr::Literal(Literal::Integer(i64::from(n)))),
                target: spg_sql::ast::CastTarget::Named("int2".into()),
            });
        }
        Value::Int(n) => Literal::Integer(i64::from(n)),
        Value::BigInt(n) => {
            return Ok(Expr::Cast {
                expr: alloc::boxed::Box::new(Expr::Literal(Literal::Integer(n))),
                target: spg_sql::ast::CastTarget::BigInt,
            });
        }
        Value::Float(x) => Literal::Float(x),
        // v7.38 (read01) — a scalar subquery returning NUMERIC (common now that
        // decimal literals are numeric) materialises back through Literal::Numeric.
        Value::Numeric { scaled, scale, .. } => Literal::Numeric {
            unscaled: scaled,
            scale,
        },
        Value::Text(s) | Value::Json(s) => Literal::String(s.into_owned()),
        // v7.38.18 — `CHAR(n)` needs its width, and the catch-all below
        // cannot carry it. That arm re-types a value through its
        // PostgreSQL type NAME, and the name for `Char(8)` is `char`,
        // which parses back as `Char(1)`: a scalar subquery over a
        // `CHAR(8)` holding `'alpha'` returned `'a'`. Silently, and on
        // both wires — PostgreSQL 18.4 answers `alpha`, and so did a
        // direct SELECT, a derived table, a CTE, a UNION and `max()`.
        // Only the scalar-subquery path went through the name.
        //
        // Both copies of this conversion get the arm. One would have
        // been the same defect at the other site.
        // v7.38.18 — and `BIT(n)` for the same reason, one step worse:
        // its name resolved to `bit varying`, which the cast target did
        // not accept, so a scalar subquery over a bit column FAILED
        // rather than answering wrongly. `bit(n)` rebuilds it exactly,
        // width and all.
        ref bits @ Value::BitString { nbits, .. } => {
            let text = crate::eval::value_to_text(bits);
            return Ok(Expr::Cast {
                expr: alloc::boxed::Box::new(Expr::Literal(Literal::String(text))),
                target: spg_sql::ast::CastTarget::Named(alloc::format!("bit({nbits})")),
            });
        }
        Value::BpChar(t) => {
            let n = t.chars().count();
            return Ok(Expr::Cast {
                expr: alloc::boxed::Box::new(Expr::Literal(Literal::String(t.into_owned()))),
                target: spg_sql::ast::CastTarget::Named(alloc::format!("char({n})")),
            });
        }
        Value::Bool(b) => Literal::Bool(b),
        // v7.39 (read01 round 54) — the oid-shaped catalog scalars. A subquery
        // like `WHERE indrelid IN (SELECT 't'::regclass)` used to die on
        // "subquery result type None not yet materialisable"; a regclass IS an
        // oid, so it materialises back as the integer the outer comparison wants.
        Value::RegClass(oid, _) | Value::RegProc(oid, _) => Literal::Integer(oid),
        // 9.0.0 — `"char"` materialises as the cast of its text form,
        // which is what `charin` reads back (byte 0 is the empty string,
        // a high byte the `\ooo` escape). A scalar subquery over a
        // catalog column — `(SELECT relkind FROM pg_class WHERE …)` —
        // answered "subquery result type not yet materialisable" the
        // moment the column carried its type.
        Value::Char1(b) => {
            return Ok(Expr::Cast {
                expr: alloc::boxed::Box::new(Expr::Literal(Literal::String(
                    crate::conversions::format_char1(b),
                ))),
                target: spg_sql::ast::CastTarget::Named(alloc::string::String::from("char1")),
            });
        }
        // v7.39 (round 511) — a tid materialises as the cast of its text
        // form, which is the only input syntax it has. Without this the
        // idiom `ctid` exists for — `DELETE … WHERE ctid NOT IN (SELECT
        // min(ctid) … GROUP BY key)` — died on "subquery result type None
        // not yet materialisable".
        Value::Tid(b, o) => {
            return Ok(Expr::Cast {
                expr: alloc::boxed::Box::new(Expr::Literal(Literal::String(alloc::format!(
                    "({b},{o})"
                )))),
                target: spg_sql::ast::CastTarget::Named(alloc::string::String::from("tid")),
            });
        }
        // v7.37 D.27 — an array-returning scalar subquery (`(SELECT
        // array_agg(...) FROM …)`) materialises through an `Expr::Array` of
        // element literals so the outer query re-evaluates it to the same array.
        Value::IntArray(items) => {
            return Ok(Expr::Array(
                items
                    .into_iter()
                    .map(|o| {
                        Expr::Literal(o.map_or(Literal::Null, |n| Literal::Integer(i64::from(n))))
                    })
                    .collect(),
            ));
        }
        Value::BigIntArray(items) => {
            return Ok(Expr::Array(
                items
                    .into_iter()
                    .map(|o| Expr::Literal(o.map_or(Literal::Null, Literal::Integer)))
                    .collect(),
            ));
        }
        Value::SmallIntArray(items) => {
            return Ok(Expr::Array(
                items
                    .into_iter()
                    .map(|o| {
                        Expr::Literal(o.map_or(Literal::Null, |n| Literal::Integer(i64::from(n))))
                    })
                    .collect(),
            ));
        }
        Value::FloatArray(items) => {
            return Ok(Expr::Array(
                items
                    .into_iter()
                    .map(|o| Expr::Literal(o.map_or(Literal::Null, Literal::Float)))
                    .collect(),
            ));
        }
        Value::TextArray(items) => {
            return Ok(Expr::Array(
                items
                    .into_iter()
                    .map(|o| Expr::Literal(o.map_or(Literal::Null, Literal::String)))
                    .collect(),
            ));
        }
        // v7.39 (round 264) — a COMPOSITE-returning scalar subquery
        // (`(SELECT ROW('a',1)::addr)`) materialises back through a ROW
        // constructor of its field literals, so the outer query rebuilds
        // the same record. Field ACCESS on it then works for free, since
        // the outer expression is an ordinary ROW.
        Value::Composite(fields) => {
            let mut args = alloc::vec::Vec::with_capacity(fields.len());
            for (_, v) in fields {
                args.push(value_to_literal_expr(v)?);
            }
            return Ok(Expr::FunctionCall {
                syntax: spg_sql::ast::CallSyntax::Written,
                name: alloc::string::String::from("row"),
                args,
            });
        }
        // v7.40.11 — an array rebuilds as the `ARRAY[…]` it came from,
        // on THIS road too. It was only on the permissive one, so a
        // placeholder or a scalar subquery carrying an array whose type
        // had no arm above fell to the text-and-cast arm below — which
        // the comment on `array_elements` records does not resolve for
        // an array, so the value arrived as text.
        other if array_elements(&other).is_some() => {
            return Ok(Expr::Array(
                array_elements(&other).expect("checked by the guard"),
            ));
        }
        // v7.38.7 — the general case, instead of one more whitelist entry.
        //
        // Every arm above names a type someone hit and reported. The list
        // grew one incident at a time and a UUID was still missing, which
        // is how a scalar subquery over sentori's tables — where every one
        // of 27 primary keys is a uuid — died on "not yet materialisable".
        //
        // A type that has a TEXT INPUT SYNTAX needs no bespoke arm: its
        // own rendering, cast back to itself, reconstructs it exactly.
        // That is what the `tid` arm above discovered and this
        // generalises, so uuid, inet, macaddr, the date/time family, money
        // and everything else shaped that way work without being
        // enumerated.
        //
        // The refusal stays for values with no such round trip — a vector,
        // a range, anything whose text form is not accepted back — because
        // materialising those wrongly would be a silent wrong answer where
        // this is a loud one.
        other => {
            let Some(ty) = other.data_type() else {
                return Err(EngineError::Unsupported(alloc::format!(
                    "subquery result type {} not yet materialisable; cast to \
                     text or integer in the inner SELECT",
                    crate::conversions::pg_type_name_for_error_opt(other.data_type())
                )));
            };
            let Some(type_name) =
                crate::conversions::regtype_oid_to_name(crate::system_catalog::pg_type_oid(ty))
            else {
                return Err(EngineError::Unsupported(alloc::format!(
                    "subquery result type {} not yet materialisable; cast to \
                     text or integer in the inner SELECT",
                    crate::conversions::pg_type_name_for_error_opt(Some(ty))
                )));
            };
            let text = crate::eval::value_to_text(&other);
            return Ok(Expr::Cast {
                expr: alloc::boxed::Box::new(Expr::Literal(Literal::String(text))),
                target: spg_sql::ast::CastTarget::Named(alloc::string::String::from(type_name)),
            });
        }
    };
    Ok(Expr::Literal(lit))
}

/// v7.13.0 — wider helper used by `INSERT … SELECT` (mailrs
/// round-5 G4). Covers the most common `Value` variants. Types
/// v7.39 (round 621) — an array's elements as expressions, so the value can
/// go back as the `ARRAY[…]` it came from.
///
/// Going through the TEXT form and a cast — the road UUID and BYTEA take —
/// does not work here, and two cuts of it proved so: neither the internal
/// spelling (`'{1,2}'::int4[]`) nor the SQL one (`::integer[]`) resolves when
/// the target is CONSTRUCTED as `CastTarget::Named`, even though
/// `SELECT '{1,2}'::integer[]` typed by hand is fine — the parser does not
/// produce a `Named` for those. Rebuilding the literal sidesteps the question:
/// `ARRAY[1,2]` is what the row was written with in the first place.
///
/// Each element goes back through this same file, so a NULL element stays
/// NULL and an element type that cannot be materialised still says so rather
/// than being quietly dropped.
///
/// v7.40.11 — through `eval::values::array_elements`, the per-type element
/// menu the rest of the engine already uses, instead of a second list that
/// named ten of the twenty-three array variants and ended in a wildcard.
///
/// The two it was missing are exactly the two sentori reported against
/// 7.40.9 (§3.8): a `PREPARE`-declared `uuid[]` or `timestamptz[]`
/// parameter reached `unnest()` as TEXT —
/// `unnest() expects an array argument, got text` — because the value fell
/// past this to the generic text-and-cast arm, whose own comment says a
/// constructed `CastTarget::Named` does not resolve for an array. `bigint[]`
/// and `text[]` had arms, so they worked; the wire path was fixed in
/// 7.39.12 and this one was not.
///
/// The ELEMENT type is carried into each element, because
/// `array_element_at` gives a `timestamptz[]`'s elements as
/// `Value::Timestamp` — the same value a `timestamp[]` has — and only the
/// declared type says which one it is.
fn array_elements(v: &Value) -> Option<alloc::vec::Vec<Expr>> {
    let items = crate::eval::values::array_elements(v)?;
    let elem_ty = v.data_type().and_then(crate::describe::array_element_type);
    items
        .into_iter()
        .map(|e| {
            if matches!(e, Value::Null) {
                Ok(Expr::Literal(Literal::Null))
            } else {
                value_to_literal_expr_typed(e, elem_ty)
            }
        })
        .collect::<Result<alloc::vec::Vec<_>, _>>()
        .ok()
}

/// that need lossy textual round-trip (BYTEA, arrays, ts*)
/// surface as an Unsupported error so the caller can add a cast
/// in the inner SELECT.
/// v7.39.13 — as [`value_to_literal_expr_permissive`], told the type the
/// value came OUT of.
///
/// `Value::Timestamp` is what a `timestamp` and a `timestamptz` both
/// hold, so a literal built from the value alone is a wall clock with
/// no offset. `INSERT … SELECT` materialises its source rows through
/// here, and the assignment on the other side then read that wall
/// clock in the session's zone: under `Asia/Tokyo` an instant copied
/// between two timestamptz columns moved nine hours, every time, with
/// no cast and no subquery anywhere in the statement.
///
/// The source column's type is right there in the same `QueryResult`
/// the rows came from — it was being discarded by a `..` pattern.
pub(crate) fn value_to_literal_expr_permissive_typed(
    v: Value,
    src: Option<spg_storage::DataType>,
) -> Result<Expr, EngineError> {
    if let (Some(spg_storage::DataType::Timestamptz), Value::Timestamp(_)) = (src, &v) {
        return value_to_literal_expr_typed(v, Some(spg_storage::DataType::Timestamptz));
    }
    value_to_literal_expr_permissive(v)
}

pub(crate) fn value_to_literal_expr_permissive(v: Value) -> Result<Expr, EngineError> {
    // v7.39 (round 621) — an ARRAY goes back through its own text form, cast
    // to its own type: the road Tid, UUID and BYTEA already take.
    //
    // Without it `INSERT INTO b SELECT * FROM a` failed outright whenever `a`
    // had an array column, for EVERY array type — so array data could not be
    // moved between tables at all, and neither could `CREATE TABLE … AS
    // SELECT` carry one. The error told the caller to "add an explicit CAST in
    // the inner SELECT"; the cast did not help either, because the value still
    // arrived here as an array on its way back to a literal.
    if let Some(elems) = array_elements(&v) {
        return Ok(Expr::Array(elems));
    }
    let lit = match v {
        Value::Null => Literal::Null,
        // v7.39 (round 189) — a bare Literal::Integer re-types to INT
        // when the value fits i32, so a BIGINT / SMALLINT subquery
        // result silently narrowed through the literal round-trip
        // (`pg_typeof((SELECT count(*) …))` came back `integer`; PG:
        // `bigint`, and sqlx typed decodes break on the mismatch).
        // Wrap in an explicit cast so the re-evaluated expression
        // keeps the original type.
        Value::SmallInt(n) => {
            return Ok(Expr::Cast {
                expr: alloc::boxed::Box::new(Expr::Literal(Literal::Integer(i64::from(n)))),
                target: spg_sql::ast::CastTarget::Named("int2".into()),
            });
        }
        Value::Int(n) => Literal::Integer(i64::from(n)),
        Value::BigInt(n) => {
            return Ok(Expr::Cast {
                expr: alloc::boxed::Box::new(Expr::Literal(Literal::Integer(n))),
                target: spg_sql::ast::CastTarget::BigInt,
            });
        }
        // 9.2.0 — `NaN`, the infinities and -0 have no numeric-literal
        // spelling: they were written `NaN.0` / `inf.0` (a syntax error on
        // replay) and `-0.0` (read back as 0).
        Value::Float(x) if !x.is_finite() || (x == 0.0 && x.is_sign_negative()) => {
            return canonical_cast(&Value::Float(x));
        }
        Value::Float(x) => Literal::Float(x),
        Value::Text(s) | Value::Json(s) => Literal::String(s.into_owned()),
        // v7.38.18 — `CHAR(n)` needs its width, and the catch-all below
        // cannot carry it. That arm re-types a value through its
        // PostgreSQL type NAME, and the name for `Char(8)` is `char`,
        // which parses back as `Char(1)`: a scalar subquery over a
        // `CHAR(8)` holding `'alpha'` returned `'a'`. Silently, and on
        // both wires — PostgreSQL 18.4 answers `alpha`, and so did a
        // direct SELECT, a derived table, a CTE, a UNION and `max()`.
        // Only the scalar-subquery path went through the name.
        //
        // Both copies of this conversion get the arm. One would have
        // been the same defect at the other site.
        // v7.38.18 — and `BIT(n)` for the same reason, one step worse:
        // its name resolved to `bit varying`, which the cast target did
        // not accept, so a scalar subquery over a bit column FAILED
        // rather than answering wrongly. `bit(n)` rebuilds it exactly,
        // width and all.
        ref bits @ Value::BitString { nbits, .. } => {
            let text = crate::eval::value_to_text(bits);
            return Ok(Expr::Cast {
                expr: alloc::boxed::Box::new(Expr::Literal(Literal::String(text))),
                target: spg_sql::ast::CastTarget::Named(alloc::format!("bit({nbits})")),
            });
        }
        Value::BpChar(t) => {
            let n = t.chars().count();
            return Ok(Expr::Cast {
                expr: alloc::boxed::Box::new(Expr::Literal(Literal::String(t.into_owned()))),
                target: spg_sql::ast::CastTarget::Named(alloc::format!("char({n})")),
            });
        }
        Value::Bool(b) => Literal::Bool(b),
        // v7.39 (read01 round 54) — the oid-shaped catalog scalars. A subquery
        // like `WHERE indrelid IN (SELECT 't'::regclass)` used to die on
        // "subquery result type None not yet materialisable"; a regclass IS an
        // oid, so it materialises back as the integer the outer comparison wants.
        Value::RegClass(oid, _) | Value::RegProc(oid, _) => Literal::Integer(oid),
        // v7.39 (round 511) — a tid materialises as the cast of its text
        // form, which is the only input syntax it has. Without this the
        // idiom `ctid` exists for — `DELETE … WHERE ctid NOT IN (SELECT
        // min(ctid) … GROUP BY key)` — died on "subquery result type None
        // not yet materialisable".
        Value::Tid(b, o) => {
            return Ok(Expr::Cast {
                expr: alloc::boxed::Box::new(Expr::Literal(Literal::String(alloc::format!(
                    "({b},{o})"
                )))),
                target: spg_sql::ast::CastTarget::Named(alloc::string::String::from("tid")),
            });
        }
        Value::Vector(xs) => Literal::Vector(xs.into_owned()),
        // Date / Timestamp / Timestamptz / Numeric round-trip
        // through a TEXT literal that `coerce_value` re-parses
        // against the target column type.
        // 9.2.0 — through the type's own text form, which knows the
        // infinities and BC; see `canonical_cast`.
        v @ Value::Date(_) => return canonical_cast(&v),
        // Untyped, as before: `timestamp` and `timestamptz` both hold this
        // value, and a cast to either would be read in the session's zone
        // by the other. The target column parses the text; only the text
        // changes, to the canonical form (the infinities and BC).
        v @ Value::Timestamp(_) => Literal::String(crate::eval::values::value_to_text_typed(
            &v,
            &spg_storage::DataType::Timestamp,
        )),
        Value::Numeric {
            scaled,
            scale,
            kind,
        } => Literal::String(crate::eval::format_numeric_kind(kind, scaled, scale)),
        // v7.37.43-T4 — UUID round-trips through its canonical
        // 8-4-4-4-12 hex text form. `coerce_value` against a UUID
        // target column re-parses the literal back to `Value::Uuid`.
        // Sentori migration 0009_quotas.sql backfills `org_quotas`
        // from `orgs.id` (UUID PK), which exercises this materialise
        // shape on every sqlx-migrate user porting a UUID-keyed
        // schema. Pre-T4 this failed with "INSERT … SELECT cannot
        // materialise value of type Some(Uuid)" and broke the
        // backfill in 0009 plus every analogous DDL+backfill pair.
        Value::Uuid(bytes) => Literal::String(spg_storage::format_uuid(&bytes)),
        // BYTEA: hex-encode through `\x…` literal so re-parse
        // recognises bytea. PG's text form for bytea is `\\xHEX`
        // (single backslash on the wire, escaped here for Rust).
        Value::Bytes(bs) => {
            let mut s = alloc::string::String::with_capacity(2 + bs.len() * 2);
            s.push_str("\\x");
            for b in bs.iter() {
                use core::fmt::Write;
                let _ = write!(&mut s, "{b:02x}");
            }
            Literal::String(s)
        }
        // v7.38.14 — tsvector round-trips through its canonical text form,
        // the way UUID and bytea do above. Before this, the full-text shape
        // `INSERT INTO t SELECT to_tsvector('english', …) FROM …` was
        // refused, and refused with advice nobody could act on: the error
        // said to add an explicit CAST to the inner SELECT, and adding one
        // changed nothing, because the value ALREADY had the target type.
        // An error that tells you to do the thing you just did is worse
        // than one that says only "unsupported".
        Value::TsVector(lexemes) => {
            Literal::String(crate::eval::textsearch::format_tsvector(&lexemes))
        }
        // 9.2.0 — every other type through its own text form (below).
        other => return canonical_cast(&other),
    };
    Ok(Expr::Literal(lit))
}

/// 9.2.0 — `v` written as its type's canonical text, cast back to that
/// type: the output → input round trip PostgreSQL promises for every type,
/// and the one this file had re-implemented type by type. Those arms wrote
/// `date 'infinity'` as `'294247-01-10'` (the live server stored that),
/// could not write a BC date, and refused `real`, `time`, `timetz`,
/// `interval`, `inet`, `cidr`, `macaddr` and the ranges outright — as a
/// bound parameter too, since a prepared statement is executed through
/// this. What goes into the write-ahead log is this text, and recovery
/// parses it: `e2e_literal_round_trip_920` holds every type to it.
fn canonical_cast(v: &Value) -> Result<Expr, EngineError> {
    let refused = || {
        let ty = crate::conversions::pg_type_name_for_error_opt(v.data_type());
        EngineError::Unsupported(alloc::format!(
            "a value of type {ty} cannot be written back as SQL. \
             This is a gap in SPG, not something the query can work \
             around: the value already has that type."
        ))
    };
    let Some(dt) = v.data_type() else {
        return Err(refused());
    };
    let text = crate::eval::values::value_to_text_typed(v, &dt);
    let name = crate::conversions::pg_type_name_for_error(dt);
    // The one-word spellings the expression parser reads as type names.
    let ty = match name.as_str() {
        "double precision" => "float8",
        "time without time zone" => "time",
        "time with time zone" => "timetz",
        "timestamp without time zone" => "timestamp",
        "timestamp with time zone" => "timestamptz",
        other => other,
    };
    let sql = alloc::format!("CAST('{}' AS {ty})", text.replace('\'', "''"));
    spg_sql::parser::parse_expression(&sql).map_err(|_| refused())
}

pub(crate) fn format_numeric(scaled: i128, scale: u16) -> String {
    if scale == 0 {
        return alloc::format!("{scaled}");
    }
    let abs = scaled.unsigned_abs();
    let divisor = 10u128.pow(u32::from(scale));
    let whole = abs / divisor;
    let frac = abs % divisor;
    let sign = if scaled < 0 { "-" } else { "" };
    alloc::format!("{sign}{whole}.{frac:0width$}", width = usize::from(scale))
}

/// v6.1.1 — walk the prepared `Statement` AST and replace every
/// `Expr::Placeholder(n)` with `Expr::Literal(value_to_literal(
/// params[n-1]))`. The dispatch downstream sees a `Statement`
/// indistinguishable from a simple-query parse, so the exec path
/// stays unchanged.
///
/// Errors fall into one shape: a `$N` references past the bound
/// `params.len()`. Out-of-range happens when the Bind didn't
/// supply enough values; pgwire surfaces this as a protocol error
/// to the client.
/// v7.15.0 — rewrite every (potentially-qualified) column
/// identifier matching `old` to `new` in a stored SQL source
/// string. Used by `ALTER TABLE … RENAME COLUMN` to patch
/// CHECK predicate sources, partial-index predicate sources,
/// and runtime DEFAULT expression sources before they get
/// re-parsed on the next INSERT/UPDATE.
///
/// Round-trips through the parser, so the rewritten output is
/// the canonical Display form (matches what the engine stores
/// for fresh predicates). If the source doesn't parse, surfaces
/// the parse error — the invariant that stored predicates are
/// in canonical Display form means a parse failure here is a
/// real bug, not a user mistake to swallow.
pub(crate) fn rewrite_column_in_source(
    src: &str,
    old: &str,
    new: &str,
) -> Result<alloc::string::String, EngineError> {
    let mut expr = spg_sql::parser::parse_expression(src).map_err(|e| {
        EngineError::Unsupported(alloc::format!(
            "ALTER TABLE RENAME COLUMN: stored predicate source {src:?} \
             failed to parse for rewrite ({e})"
        ))
    })?;
    rewrite_column_in_expr(&mut expr, old, new);
    Ok(alloc::format!("{expr}"))
}

/// v7.15.0 — Expr walker that swaps `Expr::Column { name: old, .. }`
/// for `Expr::Column { name: new, .. }`. Qualifier is preserved
/// (e.g. `t.old` → `t.new`); a foreign-table qualifier still
/// gets rewritten because the AST has no way to tell us this
/// predicate is on table T versus table T2 — predicate sources
/// in SPG are always scoped to the owning table, so any
/// qualifier present is either redundant or wrong.
fn rewrite_column_in_expr(e: &mut Expr, old: &str, new: &str) {
    match e {
        Expr::Collate { expr, .. } | Expr::NamedArg { expr, .. } => {
            rewrite_column_in_expr(expr, old, new)
        }
        Expr::Variadic(expr) => rewrite_column_in_expr(expr, old, new),
        Expr::AggregateOrdered { call, order_by, .. } => {
            rewrite_column_in_expr(call, old, new);
            for o in order_by.iter_mut() {
                rewrite_column_in_expr(&mut o.expr, old, new);
            }
        }
        Expr::Column(c) => {
            if c.name.eq_ignore_ascii_case(old) {
                c.name = new.to_string();
            }
        }
        Expr::Binary { lhs, rhs, .. } => {
            rewrite_column_in_expr(lhs, old, new);
            rewrite_column_in_expr(rhs, old, new);
        }
        Expr::Unary { expr, .. }
        | Expr::Cast { expr, .. }
        | Expr::IsNull { expr, .. }
        | Expr::BoolTest { expr, .. }
        | Expr::FieldAccess { base: expr, .. } => {
            rewrite_column_in_expr(expr, old, new);
        }
        Expr::FunctionCall { args, .. } => {
            for a in args {
                rewrite_column_in_expr(a, old, new);
            }
        }
        Expr::Like { expr, pattern, .. } => {
            rewrite_column_in_expr(expr, old, new);
            rewrite_column_in_expr(pattern, old, new);
        }
        Expr::Extract { source, .. } => rewrite_column_in_expr(source, old, new),
        Expr::WindowFunction {
            args,
            partition_by,
            order_by,
            ..
        } => {
            for a in args {
                rewrite_column_in_expr(a, old, new);
            }
            for p in partition_by {
                rewrite_column_in_expr(p, old, new);
            }
            for (o, _, _) in order_by {
                rewrite_column_in_expr(o, old, new);
            }
        }
        Expr::Array(items) => {
            for elem in items {
                rewrite_column_in_expr(elem, old, new);
            }
        }
        Expr::ArraySubscript { target, index } => {
            rewrite_column_in_expr(target, old, new);
            rewrite_column_in_expr(index, old, new);
        }
        Expr::ArraySlice { target, lo, hi } => {
            rewrite_column_in_expr(target, old, new);
            if let Some(l) = lo {
                rewrite_column_in_expr(l, old, new);
            }
            if let Some(h) = hi {
                rewrite_column_in_expr(h, old, new);
            }
        }
        Expr::AnyAll { expr, array, .. } => {
            rewrite_column_in_expr(expr, old, new);
            rewrite_column_in_expr(array, old, new);
        }
        Expr::InList { expr, list, .. } => {
            rewrite_column_in_expr(expr, old, new);
            for item in list {
                rewrite_column_in_expr(item, old, new);
            }
        }
        Expr::Case {
            operand,
            branches,
            else_branch,
        } => {
            if let Some(o) = operand {
                rewrite_column_in_expr(o, old, new);
            }
            for (w, t) in branches {
                rewrite_column_in_expr(w, old, new);
                rewrite_column_in_expr(t, old, new);
            }
            if let Some(e) = else_branch {
                rewrite_column_in_expr(e, old, new);
            }
        }
        // Stored predicate sources never contain subqueries —
        // CHECK / partial-index / runtime_default are all scalar.
        // If a future feature changes that, recurse here.
        Expr::ScalarSubquery(_)
        | Expr::Exists { .. }
        | Expr::InSubquery { .. }
        | Expr::RowInSubquery { .. }
        | Expr::RowCmpSubquery { .. } => {}
        Expr::Literal(_) | Expr::Placeholder(_) => {}
    }
}

/// v7.16.0 — walks a parsed statement and replaces every
/// `Expr::Placeholder(N)` with the corresponding `params[N-1]`
/// re-encoded as an `Expr::Literal`. Used internally by
/// `Engine::execute_prepared` AND surfaced for the spg-embedded
/// WAL path (which needs the bind-final AST so replay sees a
/// simple-query-shaped statement, not a `$1`-shaped one). Errors
/// when a placeholder references an index past the params slice.
pub fn substitute_placeholders(
    stmt: &mut Statement,
    params: &[Value<'static>],
) -> Result<(), EngineError> {
    match stmt {
        Statement::Select(s) => substitute_select(s, params)?,
        Statement::Insert(ins) => {
            for row in &mut ins.rows {
                for e in row {
                    substitute_expr(e, params)?;
                }
            }
            // ON CONFLICT DO UPDATE assignments / WHERE can carry
            // placeholders too (`… DO UPDATE SET reason = $2` —
            // mailrs embed round-12).
            if let Some(clause) = &mut ins.on_conflict
                && let spg_sql::ast::OnConflictAction::Update {
                    assignments,
                    where_,
                } = &mut clause.action
            {
                for (_, e) in assignments.iter_mut() {
                    substitute_expr(e, params)?;
                }
                if let Some(w) = where_ {
                    substitute_expr(w, params)?;
                }
            }
            // v7.33 (A1) — `INSERT INTO t SELECT … WHERE x = $1`: the
            // inner SELECT carries placeholders too. Without this a
            // prepared INSERT…SELECT hit the inner SELECT with an
            // unbound `$N` (reachable now the server WALs prepared
            // writes — bind-final render walks the same statement).
            if let Some(sel) = &mut ins.select_source {
                substitute_select(sel, params)?;
            }
        }
        Statement::Update(u) => {
            for (_, e) in &mut u.assignments {
                substitute_expr(e, params)?;
            }
            if let Some(w) = &mut u.where_ {
                substitute_expr(w, params)?;
            }
        }
        Statement::Delete(d) => {
            if let Some(w) = &mut d.where_ {
                substitute_expr(w, params)?;
            }
        }
        // v7.39 (round 225) — the EXPLAIN body is a whole Statement now
        // (SELECT or DML); recurse through the generic walker.
        Statement::Explain(e) => substitute_placeholders(&mut e.inner, params)?,
        // v7.39 (round 149) — prepared MERGE: `$N` may appear in the ON
        // condition, WHEN filters, action exprs, and RETURNING.
        Statement::Merge(m) => walk_merge_exprs_mut(m, &mut |e| substitute_expr(e, params))?,
        // Other statements (CREATE / BEGIN / SHOW / …) have no
        // expression slots; no walk needed.
        _ => {}
    }
    Ok(())
}

/// v7.25.1 (mailrs round-18) — THE canonical mutable traversal of
/// every expression slot in a SelectStatement, including every
/// nested SelectStatement (CTE bodies, UNION peers, LATERAL derived
/// tables) and the JOIN ON conditions. Round-12 #7b and round-18
/// were both "a hand-rolled Select walker forgot one subtree";
/// every whole-statement rewrite pass (placeholders, clock) must go
/// through here so a new AST slot only needs adding once.
/// Expression-INTERNAL recursion (into subquery nodes inside an
/// Expr) stays the visitor's own responsibility.
/// v7.40.8 — every Expr slot a FROM item carries, not just its LATERAL
/// subquery.
///
/// A `TableRef` holds three: the LATERAL subquery, `unnest_expr` and
/// `generate_series_args`. The walk visited the first, so a `$N` inside
/// `unnest($1)` or `generate_series($1, $2)` was never substituted and
/// reached evaluation as a bare placeholder against an empty parameter
/// buffer — `parameter $1 referenced but only 0 bound by client`, on a
/// statement whose parameter had plainly arrived, because `= ANY($1)`
/// in the same shape read it.
///
/// Reported by a customer against 7.40.7 as a live 500. Every fixture
/// in the tree used a literal array in that position, which is what let
/// it survive; `generate_series` had the same hole and nobody had hit
/// it yet.
///
/// One function so a fourth slot added to `TableRef` has one place to
/// be added to, rather than two call sites that have to agree.
fn walk_table_ref_exprs_mut(
    tref: &mut spg_sql::ast::TableRef,
    f: &mut impl FnMut(&mut Expr) -> Result<(), EngineError>,
) -> Result<(), EngineError> {
    tref.try_for_each_slot_mut(&mut |slot| match slot {
        spg_sql::ast::FromSlot::Expr(e) => f(e),
        spg_sql::ast::FromSlot::Select(sub) => walk_select_exprs_mut(sub, f),
    })
}

pub(crate) fn walk_select_exprs_mut(
    s: &mut SelectStatement,
    f: &mut impl FnMut(&mut Expr) -> Result<(), EngineError>,
) -> Result<(), EngineError> {
    for cte in &mut s.ctes {
        // v7.37.43-T4.4 — modifying CTE bodies (INSERT/UPDATE/DELETE)
        // have their own expression slots; walk each variant
        // explicitly through the dml-statement helpers.
        match &mut cte.body {
            spg_sql::ast::CteBody::Select(s2) => walk_select_exprs_mut(s2, f)?,
            spg_sql::ast::CteBody::Insert(ins) => walk_insert_exprs_mut(ins, f)?,
            spg_sql::ast::CteBody::Update(upd) => walk_update_exprs_mut(upd, f)?,
            spg_sql::ast::CteBody::Delete(del) => walk_delete_exprs_mut(del, f)?,
            spg_sql::ast::CteBody::Merge(m2) => walk_merge_exprs_mut(m2, f)?,
        }
    }
    for item in &mut s.items {
        if let SelectItem::Expr { expr, .. } = item {
            f(expr)?;
        }
    }
    if let Some(from) = &mut s.from {
        walk_table_ref_exprs_mut(&mut from.primary, f)?;
        for j in &mut from.joins {
            walk_table_ref_exprs_mut(&mut j.table, f)?;
            if let Some(on) = &mut j.on {
                f(on)?;
            }
        }
    }
    if let Some(w) = &mut s.where_ {
        f(w)?;
    }
    if let Some(gs) = &mut s.group_by {
        for g in gs {
            f(g)?;
        }
    }
    if let Some(h) = &mut s.having {
        f(h)?;
    }
    for o in &mut s.order_by {
        f(&mut o.expr)?;
    }
    for (_, peer) in &mut s.unions {
        walk_select_exprs_mut(peer, f)?;
    }
    Ok(())
}

/// v7.37.43-T4.4 — walk every Expr slot in an INSERT body, including
/// per-row VALUES tuples, ON CONFLICT assignments / where, RETURNING
/// projection, and the optional INSERT…SELECT source.
pub(crate) fn walk_insert_exprs_mut(
    ins: &mut spg_sql::ast::InsertStatement,
    f: &mut impl FnMut(&mut Expr) -> Result<(), EngineError>,
) -> Result<(), EngineError> {
    for cte in &mut ins.ctes {
        match &mut cte.body {
            spg_sql::ast::CteBody::Select(s2) => walk_select_exprs_mut(s2, f)?,
            spg_sql::ast::CteBody::Insert(i2) => walk_insert_exprs_mut(i2, f)?,
            spg_sql::ast::CteBody::Update(u2) => walk_update_exprs_mut(u2, f)?,
            spg_sql::ast::CteBody::Delete(d2) => walk_delete_exprs_mut(d2, f)?,
            spg_sql::ast::CteBody::Merge(m2) => walk_merge_exprs_mut(m2, f)?,
        }
    }
    for row in &mut ins.rows {
        for cell in row.iter_mut() {
            f(cell)?;
        }
    }
    if let Some(sel) = &mut ins.select_source {
        walk_select_exprs_mut(sel, f)?;
    }
    if let Some(oc) = &mut ins.on_conflict
        && let spg_sql::ast::OnConflictAction::Update {
            assignments,
            where_,
        } = &mut oc.action
    {
        for (_, e) in assignments.iter_mut() {
            f(e)?;
        }
        if let Some(w) = where_ {
            f(w)?;
        }
    }
    if let Some(items) = &mut ins.returning {
        for it in items.iter_mut() {
            if let SelectItem::Expr { expr, .. } = it {
                f(expr)?;
            }
        }
    }
    Ok(())
}

/// v7.37.43-T4.4 — walk every Expr slot in an UPDATE body.
pub(crate) fn walk_update_exprs_mut(
    upd: &mut spg_sql::ast::UpdateStatement,
    f: &mut impl FnMut(&mut Expr) -> Result<(), EngineError>,
) -> Result<(), EngineError> {
    for cte in &mut upd.ctes {
        match &mut cte.body {
            spg_sql::ast::CteBody::Select(s2) => walk_select_exprs_mut(s2, f)?,
            spg_sql::ast::CteBody::Insert(i2) => walk_insert_exprs_mut(i2, f)?,
            spg_sql::ast::CteBody::Update(u2) => walk_update_exprs_mut(u2, f)?,
            spg_sql::ast::CteBody::Delete(d2) => walk_delete_exprs_mut(d2, f)?,
            spg_sql::ast::CteBody::Merge(m2) => walk_merge_exprs_mut(m2, f)?,
        }
    }
    for (_, e) in upd.assignments.iter_mut() {
        f(e)?;
    }
    if let Some(w) = &mut upd.where_ {
        f(w)?;
    }
    if let Some(items) = &mut upd.returning {
        for it in items.iter_mut() {
            if let SelectItem::Expr { expr, .. } = it {
                f(expr)?;
            }
        }
    }
    Ok(())
}

/// v7.37.43-T4.4 — walk every Expr slot in a DELETE body.
pub(crate) fn walk_delete_exprs_mut(
    del: &mut spg_sql::ast::DeleteStatement,
    f: &mut impl FnMut(&mut Expr) -> Result<(), EngineError>,
) -> Result<(), EngineError> {
    for cte in &mut del.ctes {
        match &mut cte.body {
            spg_sql::ast::CteBody::Select(s2) => walk_select_exprs_mut(s2, f)?,
            spg_sql::ast::CteBody::Insert(i2) => walk_insert_exprs_mut(i2, f)?,
            spg_sql::ast::CteBody::Update(u2) => walk_update_exprs_mut(u2, f)?,
            spg_sql::ast::CteBody::Delete(d2) => walk_delete_exprs_mut(d2, f)?,
            spg_sql::ast::CteBody::Merge(m2) => walk_merge_exprs_mut(m2, f)?,
        }
    }
    if let Some(w) = &mut del.where_ {
        f(w)?;
    }
    if let Some(items) = &mut del.returning {
        for it in items.iter_mut() {
            if let SelectItem::Expr { expr, .. } = it {
                f(expr)?;
            }
        }
    }
    Ok(())
}

/// v7.39 (round 149) — walk every Expr slot in a MERGE body: the ON
/// join condition, each WHEN clause's AND-filter and action exprs
/// (INSERT values / UPDATE assignments), the RETURNING projection,
/// the optional subquery source, and any nested CTEs.
pub(crate) fn walk_merge_exprs_mut(
    m: &mut spg_sql::ast::MergeStatement,
    f: &mut impl FnMut(&mut Expr) -> Result<(), EngineError>,
) -> Result<(), EngineError> {
    for cte in &mut m.ctes {
        match &mut cte.body {
            spg_sql::ast::CteBody::Select(s2) => walk_select_exprs_mut(s2, f)?,
            spg_sql::ast::CteBody::Insert(i2) => walk_insert_exprs_mut(i2, f)?,
            spg_sql::ast::CteBody::Update(u2) => walk_update_exprs_mut(u2, f)?,
            spg_sql::ast::CteBody::Delete(d2) => walk_delete_exprs_mut(d2, f)?,
            spg_sql::ast::CteBody::Merge(m2) => walk_merge_exprs_mut(m2, f)?,
        }
    }
    if let Some(sel) = &mut m.source_select {
        walk_select_exprs_mut(sel, f)?;
    }
    f(&mut m.on)?;
    for clause in &mut m.clauses {
        if let Some(c) = &mut clause.condition {
            f(c)?;
        }
        match &mut clause.action {
            spg_sql::ast::MergeAction::Insert { values, .. } => {
                for v in values.iter_mut() {
                    f(v)?;
                }
            }
            spg_sql::ast::MergeAction::Update { assignments } => {
                for (_, e) in assignments.iter_mut() {
                    f(e)?;
                }
            }
            spg_sql::ast::MergeAction::Delete | spg_sql::ast::MergeAction::DoNothing => {}
        }
    }
    if let Some(items) = &mut m.returning {
        for it in items.iter_mut() {
            if let SelectItem::Expr { expr, .. } = it {
                f(expr)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn substitute_select(
    s: &mut SelectStatement,
    params: &[Value<'static>],
) -> Result<(), EngineError> {
    walk_select_exprs_mut(s, &mut |e| substitute_expr(e, params))?;
    // v7.25.1 — LIMIT/OFFSET placeholders inside CTE bodies and
    // UNION peers resolve through their own recursion (the walker
    // above only visits Expr slots), so handle them per nested
    // statement here.
    for cte in &mut s.ctes {
        if let Some(sel) = cte.body.as_select_mut() {
            resolve_limit_offset_placeholders(sel, params)?;
        }
        // Modifying CTE bodies don't carry top-level LIMIT/OFFSET
        // (PG syntax forbids LIMIT/OFFSET on INSERT/DELETE; UPDATE
        // RETURNING similarly); inner SELECT/FROM walks happen
        // through `walk_select_exprs_mut`'s recursion above.
    }
    for (_, peer) in &mut s.unions {
        resolve_limit_offset_placeholders(peer, params)?;
    }
    // v7.40.10 — a FROM item's subquery carries its own LIMIT/OFFSET
    // and is neither a CTE nor a UNION peer. See the note in
    // `resolve_limit_offset_placeholders`.
    if let Some(from) = &mut s.from {
        if let Some(sub) = &mut from.primary.lateral_subquery {
            resolve_limit_offset_placeholders(sub, params)?;
        }
        for j in &mut from.joins {
            if let Some(sub) = &mut j.table.lateral_subquery {
                resolve_limit_offset_placeholders(sub, params)?;
            }
        }
    }
    // v7.9.24 — LIMIT $N / OFFSET $N placeholder resolution.
    // mailrs H2. After this pass each LIMIT/OFFSET that was a
    // Placeholder is rewritten to Literal so the existing
    // `LimitExpr::as_literal` path consumes a concrete u32.
    if let Some(le) = s.limit.take() {
        s.limit = Some(resolve_limit_placeholder(le, params)?);
    }
    if let Some(le) = s.offset.take() {
        s.offset = Some(resolve_limit_placeholder(le, params)?);
    }
    Ok(())
}

/// v7.25.1 — recursive LIMIT/OFFSET placeholder resolution for
/// nested statements (CTE bodies / UNION peers).
fn resolve_limit_offset_placeholders(
    s: &mut SelectStatement,
    params: &[Value<'static>],
) -> Result<(), EngineError> {
    if let Some(le) = s.limit.take() {
        s.limit = Some(resolve_limit_placeholder(le, params)?);
    }
    if let Some(le) = s.offset.take() {
        s.offset = Some(resolve_limit_placeholder(le, params)?);
    }
    for cte in &mut s.ctes {
        if let Some(sel) = cte.body.as_select_mut() {
            resolve_limit_offset_placeholders(sel, params)?;
        }
    }
    for (_, peer) in &mut s.unions {
        resolve_limit_offset_placeholders(peer, params)?;
    }
    // v7.40.10 — and a FROM item's subquery, which is neither a CTE nor
    // a UNION peer.
    //
    // A derived table's `LIMIT $n` was never substituted, so it reached
    // execution as a placeholder and the limit was dropped: the
    // statement returned every row, with no error. Reported against
    // 7.40.9. Measured boundary, five rows and `LIMIT $1` bound to 2 —
    // top level, `OFFSET`, `FOR UPDATE SKIP LOCKED`, a CTE, an `IN`
    // subquery and a scalar subquery all correct; a derived table and a
    // LATERAL both returned all five.
    //
    // The expression walk DOES descend into these subqueries, which is
    // why `WHERE x = $1` inside one has always worked. A `LimitExpr` is
    // not an `Expr`, so it was never on that walk's route — the same
    // gap the walk itself had for `unnest_expr` in 7.40.8, one field
    // along.
    //
    // The shape this cost a deployment: `INSERT … SELECT … FROM (…
    // ORDER BY … LIMIT $n) x`, capping a push send's audience. It
    // inserted every matching row.
    if let Some(from) = &mut s.from {
        if let Some(sub) = &mut from.primary.lateral_subquery {
            resolve_limit_offset_placeholders(sub, params)?;
        }
        for j in &mut from.joins {
            if let Some(sub) = &mut j.table.lateral_subquery {
                resolve_limit_offset_placeholders(sub, params)?;
            }
        }
    }
    Ok(())
}

fn resolve_limit_placeholder(
    le: spg_sql::ast::LimitExpr,
    params: &[Value<'static>],
) -> Result<spg_sql::ast::LimitExpr, EngineError> {
    use spg_sql::ast::LimitExpr;
    match le {
        LimitExpr::Literal(_) => Ok(le),
        // v7.39 (round 305) — a non-constant row-count expression gets
        // its value later, from the engine's `resolve_limit_exprs` pass
        // at dispatch, where a subquery can actually be evaluated. Its
        // own `$N` nodes have to be substituted here though: the walk
        // above visits the SELECT's Expr slots, and a row-count
        // expression is not one of them, so `LIMIT ($1 + 1)` would
        // otherwise reach evaluation still holding a placeholder.
        LimitExpr::Expr(mut e) => {
            substitute_expr(&mut e, params)?;
            Ok(LimitExpr::Expr(e))
        }
        LimitExpr::Placeholder(n) => {
            let idx = usize::from(n).saturating_sub(1);
            let v = params.get(idx).ok_or_else(|| {
                EngineError::Eval(EvalError::PlaceholderOutOfRange {
                    n,
                    bound: u16::try_from(params.len()).unwrap_or(u16::MAX),
                })
            })?;
            let int = match v {
                Value::SmallInt(x) => Some(i64::from(*x)),
                Value::Int(x) => Some(i64::from(*x)),
                Value::BigInt(x) => Some(*x),
                _ => None,
            }
            .ok_or_else(|| {
                EngineError::Unsupported(alloc::format!(
                    "LIMIT/OFFSET ${n} bound to non-integer {v:?}"
                ))
            })?;
            if int < 0 {
                return Err(EngineError::Unsupported(alloc::format!(
                    "LIMIT/OFFSET ${n} bound to negative value {int}"
                )));
            }
            let bounded = u32::try_from(int).map_err(|_| {
                EngineError::Unsupported(alloc::format!(
                    "LIMIT/OFFSET ${n} value {int} exceeds u32 range"
                ))
            })?;
            Ok(LimitExpr::Literal(bounded))
        }
    }
}

fn substitute_expr(e: &mut Expr, params: &[Value<'static>]) -> Result<(), EngineError> {
    if let Expr::Placeholder(n) = e {
        let idx = usize::from(*n).saturating_sub(1);
        let v = params.get(idx).ok_or_else(|| {
            EngineError::Eval(EvalError::PlaceholderOutOfRange {
                n: *n,
                bound: u16::try_from(params.len()).unwrap_or(u16::MAX),
            })
        })?;
        // v7.40.11 — through the EXPRESSION funnel, not the Literal one.
        //
        // `clock::value_to_literal` returns a `Literal`, which cannot
        // express an array at all beyond the three variants
        // `Literal::{Text,Int,BigInt}Array` — and its last arm renders
        // anything else with `{v:?}`. So a `PREPARE`-declared `uuid[]`
        // or `timestamptz[]` parameter arrived as the Rust Debug form of
        // the value, and the reporter got the internal spelling back in
        // a user-facing error:
        //
        //   ERROR:  malformed array literal: "UuidArray([Some([0, 0, …, 1])])"
        //
        // and, where the coercion did not raise,
        // `unnest() expects an array argument, got text`. `bigint[]` and
        // `text[]` had `Literal` arms, so those two worked and every
        // other element type did not — measured here for `numeric[]` and
        // `inet[]` as well as the two reported (sentori §3.8).
        //
        // The permissive road rebuilds an array as the `ARRAY[…]` it came
        // from, through the per-type element menu the rest of the engine
        // uses, and a scalar through its own text form cast back to its
        // own type. A value with no round trip raises here instead of
        // being Debug-printed into the statement.
        *e = value_to_literal_expr_permissive(v.clone())?;
        return Ok(());
    }
    match e {
        Expr::Collate { expr, .. } | Expr::NamedArg { expr, .. } => substitute_expr(expr, params)?,
        Expr::Variadic(expr) => substitute_expr(expr, params)?,
        Expr::AggregateOrdered { call, order_by, .. } => {
            substitute_expr(call, params)?;
            for o in order_by.iter_mut() {
                substitute_expr(&mut o.expr, params)?;
            }
        }
        Expr::Binary { lhs, rhs, .. } => {
            substitute_expr(lhs, params)?;
            substitute_expr(rhs, params)?;
        }
        Expr::Unary { expr, .. }
        | Expr::Cast { expr, .. }
        | Expr::IsNull { expr, .. }
        | Expr::BoolTest { expr, .. }
        | Expr::FieldAccess { base: expr, .. } => {
            substitute_expr(expr, params)?;
        }
        Expr::FunctionCall { args, .. } => {
            for a in args {
                substitute_expr(a, params)?;
            }
        }
        Expr::Like { expr, pattern, .. } => {
            substitute_expr(expr, params)?;
            substitute_expr(pattern, params)?;
        }
        Expr::Extract { source, .. } => substitute_expr(source, params)?,
        Expr::ScalarSubquery(s) => substitute_select(s, params)?,
        Expr::Exists { subquery, .. } => substitute_select(subquery, params)?,
        Expr::InSubquery { expr, subquery, .. } => {
            substitute_expr(expr, params)?;
            substitute_select(subquery, params)?;
        }
        Expr::RowInSubquery { row, subquery, .. } => {
            for el in row.iter_mut() {
                substitute_expr(el, params)?;
            }
            substitute_select(subquery, params)?;
        }
        Expr::RowCmpSubquery { row, subquery, .. } => {
            for el in row.iter_mut() {
                substitute_expr(el, params)?;
            }
            substitute_select(subquery, params)?;
        }
        Expr::WindowFunction {
            args,
            partition_by,
            order_by,
            ..
        } => {
            for a in args {
                substitute_expr(a, params)?;
            }
            for p in partition_by {
                substitute_expr(p, params)?;
            }
            for (e, _, _) in order_by {
                substitute_expr(e, params)?;
            }
        }
        Expr::Literal(_) | Expr::Column(_) => {}
        // Already handled above.
        Expr::Placeholder(_) => unreachable!("Placeholder handled at top of fn"),
        Expr::Array(items) => {
            for elem in items {
                substitute_expr(elem, params)?;
            }
        }
        Expr::ArraySubscript { target, index } => {
            substitute_expr(target, params)?;
            substitute_expr(index, params)?;
        }
        Expr::ArraySlice { target, lo, hi } => {
            substitute_expr(target, params)?;
            if let Some(l) = lo {
                substitute_expr(l, params)?;
            }
            if let Some(h) = hi {
                substitute_expr(h, params)?;
            }
        }
        Expr::AnyAll { expr, array, .. } => {
            substitute_expr(expr, params)?;
            substitute_expr(array, params)?;
        }
        Expr::InList { expr, list, .. } => {
            substitute_expr(expr, params)?;
            for item in list {
                substitute_expr(item, params)?;
            }
        }
        Expr::Case {
            operand,
            branches,
            else_branch,
        } => {
            if let Some(o) = operand {
                substitute_expr(o, params)?;
            }
            for (w, t) in branches {
                substitute_expr(w, params)?;
                substitute_expr(t, params)?;
            }
            if let Some(e) = else_branch {
                substitute_expr(e, params)?;
            }
        }
    }
    Ok(())
}

/// 9.0.0 — rewrite every reference to the relation `old` as `new` in a
/// stored view body. `true` when something changed.
///
/// A view body is stored as TEXT here and as a parse tree resolved to
/// oids on PostgreSQL, so a rename of a relation a view reads left the
/// view answering `relation "<old>" does not exist` and its
/// `pg_get_viewdef` still naming the old relation — measured against PG
/// 18.6, whose view keeps working and whose definition reads the new
/// name.
///
/// Two things move, not one: the FROM item's NAME, and the QUALIFIER of
/// every column that names it (`ft.id`). An unaliased FROM item is
/// qualified by the relation's own name, so leaving the qualifiers
/// behind turns the view into `UnknownQualifier` — which is what the
/// first cut did, and what a join or a `WHERE t.c` shape catches.
///
/// Neither moves where the name is SHADOWED: a CTE of that name, or a
/// FROM item aliased to it. That is what stops this reusing
/// `acl::collect_read_tables`, which over-collects on purpose — safe
/// for a privilege check, and a change of meaning here.
pub(crate) fn rename_relation_in_select(s: &mut SelectStatement, old: &str, new: &str) -> bool {
    let mut cx = RelationRename {
        old,
        new,
        hit: false,
        ctes: alloc::vec::Vec::new(),
    };
    cx.walk_select(s);
    cx.hit
}

/// 9.0.0 — does this SELECT read the relation `name`?
///
/// Asked by DROP, which PostgreSQL refuses while a view depends on the
/// relation. It is the rename to the SAME name, so the two questions
/// cannot drift apart: a reference the rename would follow is exactly
/// a reference DROP must refuse, shadowing rules and all. The statement
/// is left byte-identical.
pub(crate) fn select_reads_relation(s: &mut SelectStatement, name: &str) -> bool {
    rename_relation_in_select(s, name, name)
}

/// The walk's state: the rename, and the CTE names in scope.
struct RelationRename<'a> {
    old: &'a str,
    new: &'a str,
    hit: bool,
    ctes: alloc::vec::Vec<String>,
}

impl RelationRename<'_> {
    fn shadowed_by_cte(&self) -> bool {
        self.ctes.iter().any(|c| c.eq_ignore_ascii_case(self.old))
    }

    fn walk_select(&mut self, s: &mut SelectStatement) {
        let outer = self.ctes.len();
        // PostgreSQL makes a non-recursive CTE visible to the ones AFTER
        // it and to the body; a RECURSIVE one is visible inside itself.
        for i in 0..s.ctes.len() {
            let recursive = s.ctes[i].recursive;
            let name = s.ctes[i].name.clone();
            if recursive {
                self.ctes.push(name.clone());
            }
            self.walk_cte_body(&mut s.ctes[i].body);
            if !recursive {
                self.ctes.push(name);
            }
        }
        // A FROM item ALIASED to the old name shadows it for this level's
        // qualifiers, and so does a CTE of that name.
        let aliased = s.from.as_ref().is_some_and(|from| {
            core::iter::once(&from.primary)
                .chain(from.joins.iter().map(|j| &j.table))
                .any(|t| {
                    t.alias
                        .as_deref()
                        .is_some_and(|a| a.eq_ignore_ascii_case(self.old))
                })
        });
        let rewrite_qualifiers = !aliased && !self.shadowed_by_cte();
        if let Some(from) = &mut s.from {
            let mut tables: alloc::vec::Vec<&mut spg_sql::ast::TableRef> =
                alloc::vec::Vec::with_capacity(1 + from.joins.len());
            tables.push(&mut from.primary);
            for j in &mut from.joins {
                tables.push(&mut j.table);
            }
            for t in tables {
                self.walk_table_ref(t);
            }
            for j in &mut from.joins {
                if let Some(on) = &mut j.on {
                    self.walk_expr(on, rewrite_qualifiers);
                }
            }
        }
        for item in &mut s.items {
            if let SelectItem::Expr { expr, .. } = item {
                self.walk_expr(expr, rewrite_qualifiers);
            }
        }
        for e in [s.where_.as_mut(), s.having.as_mut()].into_iter().flatten() {
            self.walk_expr(e, rewrite_qualifiers);
        }
        if let Some(gs) = &mut s.group_by {
            for g in gs {
                self.walk_expr(g, rewrite_qualifiers);
            }
        }
        for o in &mut s.order_by {
            self.walk_expr(&mut o.expr, rewrite_qualifiers);
        }
        for (_, peer) in &mut s.unions {
            self.walk_select(peer);
        }
        self.ctes.truncate(outer);
    }

    fn walk_cte_body(&mut self, body: &mut spg_sql::ast::CteBody) {
        use spg_sql::ast::CteBody as B;
        match body {
            B::Select(s) => self.walk_select(s),
            // A view body cannot hold a modifying CTE — PostgreSQL
            // refuses it and so does `exec_create_view` — so these carry
            // no relation a rename has to follow. The destructure stays
            // total rather than silent.
            B::Insert(_) | B::Update(_) | B::Delete(_) | B::Merge(_) => {}
        }
    }

    fn walk_table_ref(&mut self, t: &mut spg_sql::ast::TableRef) {
        if t.names_a_relation() && !self.shadowed_by_cte() && t.name.eq_ignore_ascii_case(self.old)
        {
            t.name = String::from(self.new);
            self.hit = true;
        }
        let old = self.old;
        let new = self.new;
        let mut hit = self.hit;
        let mut ctes = core::mem::take(&mut self.ctes);
        let _: Result<(), core::convert::Infallible> = t.try_for_each_slot_mut(&mut |slot| {
            let mut inner = RelationRename {
                old,
                new,
                hit,
                ctes: core::mem::take(&mut ctes),
            };
            match slot {
                spg_sql::ast::FromSlot::Expr(e) => inner.walk_expr(e, false),
                spg_sql::ast::FromSlot::Select(sub) => inner.walk_select(sub),
            }
            hit = inner.hit;
            ctes = inner.ctes;
            Ok(())
        });
        self.ctes = ctes;
        self.hit = hit;
    }

    fn walk_expr(&mut self, e: &mut Expr, rewrite_qualifiers: bool) {
        match e {
            Expr::Column(c) => {
                if rewrite_qualifiers
                    && c.qualifier
                        .as_deref()
                        .is_some_and(|q| q.eq_ignore_ascii_case(self.old))
                {
                    c.qualifier = Some(String::from(self.new));
                    self.hit = true;
                }
            }
            Expr::ScalarSubquery(s) => self.walk_select(s),
            Expr::Exists { subquery, .. } => self.walk_select(subquery),
            Expr::InSubquery { expr, subquery, .. } => {
                self.walk_select(subquery);
                self.walk_expr(expr, rewrite_qualifiers);
            }
            Expr::RowInSubquery { row, subquery, .. } => {
                self.walk_select(subquery);
                for x in row {
                    self.walk_expr(x, rewrite_qualifiers);
                }
            }
            Expr::RowCmpSubquery { row, subquery, .. } => {
                self.walk_select(subquery);
                for x in row {
                    self.walk_expr(x, rewrite_qualifiers);
                }
            }
            Expr::Binary { lhs, rhs, .. } => {
                self.walk_expr(lhs, rewrite_qualifiers);
                self.walk_expr(rhs, rewrite_qualifiers);
            }
            Expr::Unary { expr, .. } | Expr::Cast { expr, .. } | Expr::IsNull { expr, .. } => {
                self.walk_expr(expr, rewrite_qualifiers);
            }
            Expr::FunctionCall { args, .. } => {
                for a in args {
                    self.walk_expr(a, rewrite_qualifiers);
                }
            }
            Expr::Case {
                operand,
                branches,
                else_branch,
            } => {
                if let Some(o) = operand {
                    self.walk_expr(o, rewrite_qualifiers);
                }
                for (c, v) in branches {
                    self.walk_expr(c, rewrite_qualifiers);
                    self.walk_expr(v, rewrite_qualifiers);
                }
                if let Some(x) = else_branch {
                    self.walk_expr(x, rewrite_qualifiers);
                }
            }
            Expr::InList { expr, list, .. } => {
                self.walk_expr(expr, rewrite_qualifiers);
                for it in list {
                    self.walk_expr(it, rewrite_qualifiers);
                }
            }
            Expr::AnyAll { expr, array, .. } => {
                self.walk_expr(expr, rewrite_qualifiers);
                self.walk_expr(array, rewrite_qualifiers);
            }
            Expr::Array(items) => {
                for it in items {
                    self.walk_expr(it, rewrite_qualifiers);
                }
            }
            Expr::ArraySubscript { target, index } => {
                self.walk_expr(target, rewrite_qualifiers);
                self.walk_expr(index, rewrite_qualifiers);
            }
            _ => {}
        }
    }
}
