//! SQL scalar-function dispatch (`apply_function`) split out of `eval.rs`
//! (cut 34): the big lowercased-name → builtin match that `eval_expr`
//! routes `Expr::Function` through. The per-builtin implementations live
//! in the sibling `eval` submodules (strings / math / regexp / encoding /
//! textsearch / datetime / cast / inet / ...) and in `eval.rs`; this
//! module reaches all of them — plus the shared value helpers and types —
//! through a single `use super::*` (the glob keeps the dispatch table's
//! wide call surface from needing dozens of explicit imports).

use super::*;

/// Dispatch on lowercased function name. v1.4 implements only a handful of
/// scalar functions; aggregates land in v1.5 alongside GROUP BY.
/// v7.36 (perf) — Step VM entry. Caller has already lowercased
/// the function name at compile time (`Step::Function { name_lower
/// }`), so dispatch skips the per-call `to_ascii_lowercase()`
/// allocation. Equivalent to `apply_function` for any already-
/// lowercase input.
// v7.37.9 T3 S6 — args relaxed from `&[Value<'static>]` to
// `&[Value<'_>]` so the Step VM's borrow-bearing stack slice can be
// passed in directly (no per-row Vec materialise). The dispatch body
// reads args by reference and constructs the result owned, so the
// lifetime relaxation is a pure signature widening — no behaviour
// change.
pub(super) fn apply_function_lower(
    name_lower: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    apply_function_dispatch(name_lower, args, ctx)
}

/// PG's on-disk width for a `numeric`, in bytes.
///
/// v7.40.11 — PostgreSQL stores the value in base-10000 groups, with a
/// six-byte short header and two bytes per group. Derived from PG 18.6
/// rather than from its source:
///
/// ```text
///   0                                6
///   1                                8
///   1.5                             10
///   12345                           10
///   123456789012345678901234567890  22
/// ```
///
/// The groups are counted on each side of the point separately, because
/// that is how the alignment falls: `1.5` is `1` and `5000` — two
/// groups, not one.
fn numeric_column_size(scaled: i128, scale: u16) -> i32 {
    const HEADER: i32 = 6;
    if scaled == 0 {
        return HEADER;
    }
    let digits = {
        let mut n = scaled.unsigned_abs();
        let mut d = 0u32;
        while n > 0 {
            n /= 10;
            d += 1;
        }
        d
    };
    let frac = u32::from(scale);
    let int_digits = digits.saturating_sub(frac);
    let groups = int_digits.div_ceil(4) + frac.div_ceil(4);
    HEADER + 2 * i32::try_from(groups.max(1)).unwrap_or(i32::MAX)
}

/// v7.38 (read01) — PG's `gcd`/`lcm` keep the wider of their two integer
/// argument widths (`gcd(int, int)` → integer, `gcd(bigint, int)` → bigint).
/// v7.39 (RLS) — the effective session role from the eval context (the
/// `SET ROLE` override in `session_gucs`, else the Admin login). Drives
/// `current_user` / `current_role` / `user`.
/// v7.39 (round 612) — a size for the concatenation, so the output is not
/// grown from zero for every row. A text argument contributes its length; a
/// rendered one a small constant.
fn concat_capacity_hint(args: &[Value<'_>]) -> usize {
    args.iter()
        .map(|v| match v {
            Value::Text(s) | Value::Json(s) => s.len(),
            Value::Null => 0,
            _ => 12,
        })
        .sum()
}

fn current_role_from_ctx(ctx: &EvalContext<'_>) -> alloc::string::String {
    ctx.session_gucs
        .and_then(|g| g.get(crate::session::CURRENT_ROLE_KEY))
        .cloned()
        // v7.39 (read01 round 51) — no SET ROLE in effect: current_user is the
        // login identity (the startup packet's `user`), not a hardcoded admin.
        .unwrap_or_else(|| session_user_from_ctx(ctx))
}

/// v7.39 (read01 round 51) — the login identity the connection authenticated
/// as. Absent (embedded engine) = the Admin default.
/// 8.0.3 — whether the session's search path leaves `public` out, so a
/// deparse has to qualify a user object's name. See `qualify`.
fn public_hidden_in(ctx: &EvalContext<'_>) -> bool {
    let path = ctx.session_gucs.and_then(|g| g.get("search_path"));
    crate::qualify::public_hidden(path.map(String::as_str), &session_user_from_ctx(ctx))
}

fn session_user_from_ctx(ctx: &EvalContext<'_>) -> alloc::string::String {
    ctx.session_gucs
        .and_then(|g| g.get(crate::session::SESSION_USER_KEY))
        .cloned()
        .unwrap_or_else(|| alloc::string::String::from("admin"))
}

fn int_width_result(v: i64, a: &Value<'_>, b: &Value<'_>) -> Value<'static> {
    let wide = matches!(a, Value::BigInt(_)) || matches!(b, Value::BigInt(_));
    match (wide, i32::try_from(v)) {
        (false, Ok(n)) => Value::Int(n),
        _ => Value::BigInt(v),
    }
}

/// v7.38 (read01) — reject a logarithm operand outside its domain with PG's
/// own wording, so `log(0)` and `log(-1)` are distinguishable.
fn check_log_domain(v: &spg_storage::bignum::BigNumeric) -> Result<(), EvalError> {
    if v.is_zero() {
        return Err(EvalError::TypeMismatch {
            detail: "cannot take logarithm of zero".into(),
        });
    }
    if v.parts().0 {
        return Err(EvalError::TypeMismatch {
            detail: "cannot take logarithm of a negative number".into(),
        });
    }
    Ok(())
}

/// v7.39 (read01 numeric.c) — the NUMERIC overload of gcd()/lcm(): Euclid on
/// the scale-aligned integer mantissas, result carrying PG's display scale
/// max(d1, d2). NaN / infinity inputs yield NaN; a non-numeric argument
/// returns None so the caller's integer path (or its error) still applies.
fn numeric_gcd_lcm(x: &Value<'_>, y: &Value<'_>, want_lcm: bool) -> Option<Value<'static>> {
    use spg_storage::bignum::BigNumeric;
    let numericish = |v: &Value<'_>| matches!(v, Value::Numeric { .. } | Value::NumericBig(_));
    let intish = |v: &Value<'_>| matches!(v, Value::SmallInt(_) | Value::Int(_) | Value::BigInt(_));
    if !(numericish(x) || numericish(y))
        || !(numericish(x) || intish(x))
        || !(numericish(y) || intish(y))
    {
        return None;
    }
    let special = |v: &Value<'_>| matches!(v, Value::Numeric { kind, .. } if *kind != spg_storage::NumericKind::Finite);
    if special(x) || special(y) {
        return Some(Value::numeric_special(spg_storage::NumericKind::NaN));
    }
    let a = crate::eval::binop::value_to_bignum(x)?;
    let b = crate::eval::binop::value_to_bignum(y)?;
    let s = a.scale().max(b.scale());
    let as_int = |v: &BigNumeric| {
        let padded = v.round_to(s);
        let (_, limbs, _) = padded.parts();
        BigNumeric::from_parts(false, limbs.to_vec(), 0)
    };
    let (mut g, mut r) = (as_int(&a), as_int(&b));
    while !r.is_zero() {
        let (_, m) = g.div_rem_int(&r);
        g = r;
        r = m;
    }
    let result_int = if want_lcm {
        if as_int(&a).is_zero() || as_int(&b).is_zero() {
            BigNumeric::from_i128(0, 0)
        } else {
            // lcm = |a / g · b|; the division by the gcd is exact.
            let (q, _) = as_int(&a).div_rem_int(&g);
            q.mul(&as_int(&b))
        }
    } else {
        g
    };
    let (_, limbs, _) = result_int.parts();
    Some(crate::eval::binop::bignum_to_value(BigNumeric::from_parts(
        false,
        limbs.to_vec(),
        s,
    )))
}

/// v7.39 (read01 ruleutils.c) — render a view body in PG's
/// pg_get_viewdef shape: ` SELECT a,\n    b\n   FROM t\n  WHERE (p);`
/// (leading space, 4-space continuation columns, 3-space FROM, 2-space
/// WHERE, trailing semicolon). `pretty` drops the redundant top-level
/// WHERE parentheses, as PG's pretty mode does. Shapes beyond a plain
/// single-table SELECT fall back to the stored single-line body.
/// v7.39.11 — the lower bound of an array's subscripts. 1 for every
/// array type; 0 for PG's catalog vectors, whose subscripts and
/// `array_position` results both start there. Measured on PG 18.6 with
/// `(b, c)` indexed: `array_position(indkey, 2::smallint)` answers 0,
/// not 1.
fn array_lower_bound(v: &Value) -> i32 {
    i32::from(!matches!(v, Value::Int2Vector(_) | Value::OidVector(_)))
}

pub(crate) fn pg_viewdef_render(body: &str, pretty: bool) -> String {
    pg_viewdef_render_in(body, pretty, None, None)
}

/// 8.0.3 — a body this renderer does not lay out, in the frame PG's
/// deparse always has: a leading space and a closing `;`. It came back
/// bare, and `pg_dump` — which drops the definition's last character,
/// taking it to be that `;` — cut the closing parenthesis off every view
/// over a join, a CTE or a set operation, so the dump did not restore.
fn viewdef_fallback(body: &str) -> String {
    alloc::format!(" {};", body.trim().trim_end_matches(';'))
}

/// 8.0.3 — [`pg_viewdef_render`], with every user object the body names
/// qualified when `qualify_in` is given; see `qualify`. Applied to the
/// parsed statement, because the parser drops a relation's schema and a
/// qualified text would come back bare.
pub(crate) fn pg_viewdef_render_in(
    body: &str,
    pretty: bool,
    qualify_in: Option<&spg_storage::Catalog>,
    cat: Option<&spg_storage::Catalog>,
) -> String {
    let Ok(spg_sql::ast::Statement::Select(mut stmt)) = spg_sql::parser::parse_statement(body)
    else {
        return viewdef_fallback(body);
    };
    let qualified_body;
    let body = match (qualify_in, cat) {
        (Some(cat), _) => {
            crate::qualify::qualify_select(&mut stmt, cat, &[]);
            qualified_body = alloc::format!("{}", spg_sql::ast::Statement::Select(stmt.clone()));
            qualified_body.as_str()
        }
        // 9.0.2 (C9) — a body is BOUND at CREATE, so it names every
        // relation exactly; under a path that reaches them it is written
        // bare, the way PostgreSQL writes `FROM t`.
        (None, Some(cat)) => {
            crate::qualify::write_relations_for_path(&mut stmt, cat, false);
            qualified_body = alloc::format!("{}", spg_sql::ast::Statement::Select(stmt.clone()));
            qualified_body.as_str()
        }
        (None, None) => body,
    };
    // v7.39 (round 336, V58) — GROUP BY / HAVING / ORDER BY are laid out
    // now, each on its own line at PG's own indent (measured on 18.4:
    // two spaces for GROUP BY / ORDER BY / WHERE, one for HAVING). CTEs,
    // set operations, joins and LIMIT still fall back to the stored body.
    let simple = stmt.ctes.is_empty()
        && stmt.unions.is_empty()
        && stmt.limit.is_none()
        && stmt.offset.is_none()
        && !stmt.distinct;
    let Some(from) = &stmt.from else {
        return viewdef_fallback(body);
    };
    // 9.0.0 — a join is laid out. It used to send the whole definition
    // to the fallback, which is the STORED text on one line: `INNER
    // JOIN`, `AS` aliases and an untyped constant, where PostgreSQL
    // writes the join tree over several lines and analyses the ON.
    let join_relations = from.joins.iter().all(|j| {
        j.table.lateral_subquery.is_none()
            && j.table.unnest_expr.is_none()
            && j.table.generate_series_args.is_none()
            && j.table.jsonb_each_text_arg.is_none()
            && j.table.table_fn_call.is_none()
    });
    if !simple
        || !join_relations
        || from.primary.lateral_subquery.is_some()
        || from.primary.unnest_expr.is_some()
        || from.primary.generate_series_args.is_some()
    {
        return viewdef_fallback(body);
    }
    let mut out = String::from(" SELECT ");
    let items: Vec<String> = stmt.items.iter().map(|i| viewdef_item_text(i)).collect();
    out.push_str(&items.join(",\n    "));
    out.push_str(&viewdef_from_text(from, cat, qualify_in, pretty));
    // The columns every relation in the FROM brings, which is what types
    // a constant in the predicate. A name that two relations share
    // resolves to the first, which is enough: what is read off it is the
    // TYPE, and a join whose two sides give one name two types is
    // ambiguous in the query itself.
    let cols = viewdef_columns(from, cat);
    if let Some(w) = &stmt.where_ {
        out.push_str("\n  WHERE ");
        out.push_str(&viewdef_predicate_text(w, &cols, qualify_in, pretty));
    }
    // Measured on PG 18.4: `  GROUP BY v`, ` HAVING (count(*) > 1)`,
    // `  ORDER BY id` — HAVING sits one space in, the others two.
    if let Some(g) = &stmt.group_by {
        let keys: Vec<String> = g.iter().map(|e| alloc::format!("{e}")).collect();
        out.push_str("\n  GROUP BY ");
        out.push_str(&keys.join(", "));
    }
    if let Some(h) = &stmt.having {
        out.push_str("\n HAVING ");
        out.push_str(&viewdef_predicate_text(h, &cols, qualify_in, pretty));
    }
    if !stmt.order_by.is_empty() {
        let keys: Vec<String> = stmt
            .order_by
            .iter()
            .map(|o| {
                let mut t = viewdef_expr_text(&o.expr);
                if o.desc {
                    t.push_str(" DESC");
                }
                t
            })
            .collect();
        out.push_str("\n  ORDER BY ");
        out.push_str(&keys.join(", "));
    }
    out.push(';');
    out
}

/// 9.0.0 — the FROM clause as PostgreSQL's deparse lays it out.
///
/// Measured on 18.6. Each comma-separated ITEM is a join tree of its
/// own; a tree with `k` explicit joins opens with `k` parentheses and
/// closes one after each join, and the relations of a tree sit five
/// spaces in while a new item sits four:
///
/// ```text
///    FROM ((d1a a
///      JOIN d1b b ON ((a.id = b.id)))
///      JOIN d1c c ON ((c.id = a.id)))
///
///    FROM d1a a,
///     (d1b b
///      JOIN d1c c ON ((b.id = c.id)))
/// ```
fn viewdef_from_text(
    from: &spg_sql::ast::FromClause,
    cat: Option<&spg_storage::Catalog>,
    qualify_in: Option<&spg_storage::Catalog>,
    pretty: bool,
) -> String {
    // The items: the primary, then one per comma.
    let mut items: Vec<(&spg_sql::ast::TableRef, Vec<&spg_sql::ast::FromJoin>)> =
        alloc::vec![(&from.primary, Vec::new())];
    for j in &from.joins {
        if j.comma {
            items.push((&j.table, Vec::new()));
        } else if let Some(last) = items.last_mut() {
            last.1.push(j);
        }
    }
    let cols = viewdef_columns(from, cat);
    let rendered: Vec<String> = items
        .iter()
        .map(|(primary, joins)| {
            let mut s = "(".repeat(joins.len());
            s.push_str(&viewdef_relation_text(primary));
            for j in joins {
                s.push_str("\n     ");
                s.push_str(viewdef_join_keyword(j.kind));
                s.push(' ');
                s.push_str(&viewdef_relation_text(&j.table));
                match viewdef_join_using(j, from, cat) {
                    Some(using) => {
                        s.push_str(" USING (");
                        s.push_str(&using.join(", "));
                        s.push(')');
                    }
                    None => {
                        if let Some(on) = &j.on {
                            // PG wraps the ON in a pair of its own, on
                            // top of the one the predicate carries.
                            s.push_str(" ON (");
                            s.push_str(&viewdef_predicate_text(on, &cols, qualify_in, pretty));
                            s.push(')');
                        }
                    }
                }
                s.push(')');
            }
            s
        })
        .collect();
    alloc::format!("\n   FROM {}", rendered.join(",\n    "))
}

/// `t alias`, the spelling PostgreSQL's deparse uses — no `AS`.
fn viewdef_relation_text(r: &spg_sql::ast::TableRef) -> String {
    // 9.0.0 (C9) — the relation is written the way SQL spells it. The
    // name is a KEY, and its separator is not a character that can
    // travel to a client: `pg_get_viewdef` on a view over `sa.t` came
    // back as `SELECT id\n   FROM sa`, truncated there, and `pg_dump`
    // reported `definition of view "v" appears to be empty`.
    let name = spg_sql::namespace::display_key(&r.name);
    match &r.alias {
        Some(a) if *a != r.name => alloc::format!("{name} {a}"),
        _ => name,
    }
}

fn viewdef_join_keyword(kind: spg_sql::ast::JoinKind) -> &'static str {
    use spg_sql::ast::JoinKind as K;
    match kind {
        K::Left => "LEFT JOIN",
        K::Right => "RIGHT JOIN",
        K::FullOuter => "FULL JOIN",
        K::Cross => "CROSS JOIN",
        // A semi join is not reachable from SQL; an inner one is `JOIN`.
        K::Inner | K::Semi => "JOIN",
    }
}

/// The USING column list this join prints, if any. A NATURAL join is
/// deparsed by PostgreSQL as the USING it resolved to, so the common
/// columns are worked out here the same way the executor works them out.
fn viewdef_join_using(
    j: &spg_sql::ast::FromJoin,
    from: &spg_sql::ast::FromClause,
    cat: Option<&spg_storage::Catalog>,
) -> Option<Vec<String>> {
    if let Some(cols) = &j.using_cols {
        return Some(cols.clone());
    }
    if !j.natural {
        return None;
    }
    let cat = cat?;
    let right = cat.get(&j.table.name)?;
    let right_names: Vec<&str> = right
        .schema()
        .columns
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    // Every relation to the LEFT of this one contributes.
    let mut common: Vec<String> = Vec::new();
    let mut left: Vec<&spg_sql::ast::TableRef> = alloc::vec![&from.primary];
    for other in &from.joins {
        if core::ptr::eq(other, j) {
            break;
        }
        left.push(&other.table);
    }
    for l in left {
        let Some(lt) = cat.get(&l.name) else { continue };
        for c in &lt.schema().columns {
            if right_names.contains(&c.name.as_str()) && !common.contains(&c.name) {
                common.push(c.name.clone());
            }
        }
    }
    Some(common)
}

/// Every column the FROM's relations bring, for typing a constant.
fn viewdef_columns(
    from: &spg_sql::ast::FromClause,
    cat: Option<&spg_storage::Catalog>,
) -> Vec<spg_storage::ColumnSchema> {
    let Some(cat) = cat else { return Vec::new() };
    let mut out: Vec<spg_storage::ColumnSchema> = Vec::new();
    for name in core::iter::once(&from.primary.name).chain(from.joins.iter().map(|j| &j.table.name))
    {
        if let Some(t) = cat.get(name) {
            out.extend(t.schema().columns.iter().cloned());
        }
    }
    out
}

/// A view's predicate in the catalog form — the same renderer a CHECK
/// constraint and an index predicate use. It was `Display`, so a view
/// read back `(name LIKE 'x%')` where PostgreSQL reads
/// `(name ~~ 'x%'::text)`.
fn viewdef_predicate_text(
    e: &spg_sql::ast::Expr,
    cols: &[spg_storage::ColumnSchema],
    qualify_in: Option<&spg_storage::Catalog>,
    pretty: bool,
) -> String {
    let src = alloc::format!("{e}");
    crate::catalog_deparse::predicate_text_in(&src, cols, qualify_in, pretty)
        .map_or_else(|| viewdef_expr_text(e), |s| viewdef_detokenize(&s))
}

/// v7.39 (round 336, V58) — one projection item as the view definition
/// prints it. SPG's own `count_star()` spelling is PG's `count(*)`, and a
/// reflected definition must not carry the engine's internal vocabulary
/// (the same rule round 323 applied to error messages).
fn viewdef_item_text(item: &spg_sql::ast::SelectItem) -> String {
    viewdef_detokenize(&alloc::format!("{item}"))
}

fn viewdef_expr_text(e: &spg_sql::ast::Expr) -> String {
    viewdef_detokenize(&alloc::format!("{e}"))
}

fn viewdef_detokenize(s: &str) -> String {
    s.replace("count_star()", "count(*)")
}

/// v7.39 (round 510) — `random(min, max)`: a uniform draw from the CLOSED
/// range, answering in the operands' own type.
///
/// Measured on PG18: `pg_typeof(random(1,1))` is integer, bigint for bigint
/// operands and numeric for numeric ones; `random(1,1)` is 1, so both ends
/// are included; and `random(10,1)` is "lower bound must be less than or
/// equal to upper bound".
fn random_in_range(lo: &Value<'_>, hi: &Value<'_>) -> Result<Value<'static>, EvalError> {
    if matches!(lo, Value::Null) || matches!(hi, Value::Null) {
        return Ok(Value::Null);
    }
    let bounds_err = || EvalError::TypeMismatch {
        detail: "lower bound must be less than or equal to upper bound".into(),
    };
    // An inclusive draw over `[a, b]`, taken on the widest integer so the
    // full bigint range works without overflowing the span.
    let draw = |a: i64, b: i64| -> Result<i64, EvalError> {
        if a > b {
            return Err(bounds_err());
        }
        let span = (b as i128) - (a as i128) + 1;
        let pick = (super::math::prng_next_u64() as u128) % (span as u128);
        Ok(((a as i128) + pick as i128) as i64)
    };
    match (lo, hi) {
        (Value::SmallInt(a), Value::SmallInt(b)) => {
            draw(i64::from(*a), i64::from(*b)).map(|v| Value::SmallInt(v as i16))
        }
        (Value::Int(a), Value::Int(b)) => {
            draw(i64::from(*a), i64::from(*b)).map(|v| Value::Int(v as i32))
        }
        (Value::BigInt(a), Value::BigInt(b)) => draw(*a, *b).map(Value::BigInt),
        // Mixed integer widths widen to bigint, as arithmetic on them does.
        (
            Value::SmallInt(_) | Value::Int(_) | Value::BigInt(_),
            Value::SmallInt(_) | Value::Int(_) | Value::BigInt(_),
        ) => {
            let as_i64 = |v: &Value<'_>| match v {
                Value::SmallInt(n) => i64::from(*n),
                Value::Int(n) => i64::from(*n),
                Value::BigInt(n) => *n,
                _ => unreachable!(),
            };
            draw(as_i64(lo), as_i64(hi)).map(Value::BigInt)
        }
        // Numeric draws on the finer of the two scales, so `random(2.5, 2.5)`
        // answers 2.5 rather than an integer.
        (
            Value::Numeric {
                scaled: a,
                scale: sa,
                kind: ka,
            },
            Value::Numeric {
                scaled: b,
                scale: sb,
                kind: kb,
            },
        ) => {
            use spg_storage::NumericKind as NK;
            if !matches!(ka, NK::Finite) || !matches!(kb, NK::Finite) {
                return Err(EvalError::TypeMismatch {
                    detail: "random() bounds must be finite".into(),
                });
            }
            let scale = (*sa).max(*sb);
            let up = |v: i128, from: u16| v * 10i128.pow(u32::from(scale - from));
            let (a, b) = (up(*a, *sa), up(*b, *sb));
            if a > b {
                return Err(bounds_err());
            }
            let span = (b - a + 1) as u128;
            let pick = (super::math::prng_next_u64() as u128) % span;
            Ok(Value::Numeric {
                scaled: a + pick as i128,
                scale,
                kind: NK::Finite,
            })
        }
        (a, b) => Err(EvalError::TypeMismatch {
            detail: alloc::format!(
                "random() bounds must be int or numeric, got {:?} and {:?}",
                a.data_type(),
                b.data_type()
            ),
        }),
    }
}

/// v7.39.2 — does the dispatch REFUSE this argument count?
///
/// The wrong-arity check lives inside the row-time dispatch, so a query
/// over an EMPTY table never reaches it: `SELECT lower(t, n) FROM t`
/// answers zero rows and no error while `t` is empty, and raises the
/// moment it has one row — the same shape as the unknown-column defect
/// closed earlier in this release.
///
/// Refusing before the scan needs the accepted counts as DATA. This is
/// how that data is derived: ask the dispatch itself, with NULL
/// arguments, and record only the counts it answers `WrongArity` to.
/// Anything else — a value error, a type refusal, success — counts as
/// ACCEPTED, so a function whose guard is not arity-first, and a
/// variadic one that never raises `WrongArity` at all, are both
/// recorded as accepting everything. The table can under-refuse; it
/// cannot over-refuse, and that is the property that makes it safe to
/// consult before a scan.
///
/// It is called from the generator test, never at run time — some of
/// these functions have side effects (`nextval`), which is exactly why
/// the probing happens once, offline, rather than per query.
#[cfg(test)]
pub(crate) fn probe_refuses_arity(name: &str, argc: usize) -> bool {
    // v7.39.3 — SEVERAL argument fillings, and what counts as evidence.
    //
    // A count is ACCEPTED the moment any filling runs it. It is REFUSED
    // only when no filling runs and at least one answers `WrongArity`.
    // A filling that fails for some other reason — a type the function
    // will not take — says nothing either way, which is the distinction
    // the first version of this missed in both directions:
    //
    //   * NULL alone was too narrow. Some arms route on the VALUE:
    //     `"jsonb_insert" | "json_insert" if args.len() >= 3 &&
    //     matches!(&args[1], Value::Text(p) if p.starts_with('$'))`
    //     sends a MySQL-shaped call to MySQL's implementation and
    //     everything else to PostgreSQL's, which takes 3 or 4. Probed
    //     with NULLs the MySQL arm was never reached, so five arguments
    //     — ordinary MySQL — came back recorded as refused.
    //
    //   * Requiring EVERY filling to refuse was too wide. `ltrim(1,1,1)`
    //     is stopped by the type guard ahead of the dispatch, which
    //     answers a type error rather than `WrongArity`, so a genuine
    //     arity refusal was read as acceptance and `ltrim('a','b','c')`
    //     fell through to row time — where a literal has already become
    //     `text`, and the sentence read `ltrim(text, text, text)` where
    //     PostgreSQL 18.6 says `ltrim(unknown, unknown, unknown)`.
    //
    // Both dialects still have to refuse it.
    let ctx_cols: alloc::vec::Vec<ColumnSchema> = alloc::vec::Vec::new();
    for mysql in [false, true] {
        let mut ctx = crate::eval::EvalContext::new(&ctx_cols, None);
        ctx.mysql_dialect = mysql;
        let mut saw_wrong_arity = false;
        for fill in 0..PROBE_FILLINGS {
            let args: alloc::vec::Vec<Value<'static>> =
                (0..argc).map(|i| probe_arg(fill, i)).collect();
            match apply_function(name, &args, &ctx) {
                Ok(_) => return false,
                Err(EvalError::WrongArity { .. }) => saw_wrong_arity = true,
                Err(_) => {}
            }
        }
        if !saw_wrong_arity {
            return false;
        }
    }
    true
}

/// How many argument fillings [`probe_refuses_arity`] tries.
/// 9.0.0 — whether the DISPATCH knows this name at all, at any arity.
///
/// A9b's first attempt asked three static lists whether a name was a
/// function and over-refused 346 real ones, because three lists standing
/// beside a dispatch do not describe it. This asks the dispatch: a name
/// it does not know answers `function <name>(…) does not exist` to every
/// filling at every count, and anything else — a value, a wrong-arity
/// refusal, a type complaint — is the dispatch saying it knows the name.
///
/// The one shape this can still get wrong is a function that exists,
/// refuses every probe filling on TYPE, and never reports a wrong arity;
/// it would read as unknown. Under-refusal is the safe direction and
/// this is the other one, which is why the answer is CHECKED IN and
/// re-derived by a test rather than computed at runtime.
pub(crate) fn probe_knows_name(name: &str) -> bool {
    use spg_sql::ast::{CallSyntax, Expr, Literal};
    let ctx_cols: alloc::vec::Vec<ColumnSchema> = alloc::vec::Vec::new();
    let unknown_prefix = alloc::format!("function {name}(");
    let row = spg_storage::Row::new(alloc::vec::Vec::new());
    // Through `eval_expr`, not `apply_function`: several names are
    // answered BEFORE the scalar dispatch (`coercibility` in `eval.rs`
    // is one), and a probe that skips those layers calls a real
    // function unknown. This asks the path a query takes.
    for mysql in [false, true] {
        let mut ctx = crate::eval::EvalContext::new(&ctx_cols, None);
        ctx.mysql_dialect = mysql;
        for argc in 0..=8 {
            for fill in 0..PROBE_FILLINGS {
                let args: alloc::vec::Vec<Expr> = (0..argc)
                    .map(|i| match probe_arg(fill, i) {
                        Value::Text(s) => Expr::Literal(Literal::String(s.into_owned())),
                        Value::Int(n) => Expr::Literal(Literal::Integer(i64::from(n))),
                        _ => Expr::Literal(Literal::Null),
                    })
                    .collect();
                let call = Expr::FunctionCall {
                    name: alloc::string::String::from(name),
                    args,
                    syntax: CallSyntax::Written,
                };
                match crate::eval::eval_expr(&call, &row, &ctx) {
                    Ok(_) => return true,
                    Err(EvalError::TypeMismatch { detail })
                        if detail.starts_with(unknown_prefix.as_str())
                            && detail.ends_with(") does not exist") =>
                    {
                        // The dispatch's own "no such name" sentence.
                    }
                    Err(_) => return true,
                }
            }
        }
    }
    false
}

const PROBE_FILLINGS: usize = 4;

/// One filling. `0` is all-NULL (what this probe used to be), `1` is a
/// JSON document followed by `$`-paths and values — the shape the
/// value-routed arms look for — `2` is all text, `3` all integers.
fn probe_arg(fill: usize, i: usize) -> Value<'static> {
    match fill {
        1 if i == 0 => Value::Text(alloc::borrow::Cow::Borrowed("{\"a\": 1}")),
        1 if i % 2 == 1 => Value::Text(alloc::borrow::Cow::Borrowed("$.a")),
        1 => Value::Int(1),
        2 => Value::Text(alloc::borrow::Cow::Borrowed("a")),
        3 => Value::Int(1),
        _ => Value::Null,
    }
}

pub(super) fn apply_function(
    name: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    apply_function_dispatch(&name.to_ascii_lowercase(), args, ctx)
}

/// v7.38 (read01 P6.31) — count the nodes of a tsquery AST the way PG's
/// numnode() does: every lexeme term and every operator (AND / OR / NOT /
/// PHRASE) counts as one node.
/// v7.38 (read01, T17) — convert a SQL-standard SIMILAR substring pattern to an
/// anchored POSIX regex. `%`→`.*`, `_`→`.`, `<esc>"` markers become a capturing
/// group boundary (`(` then `)`) so the group-extracting POSIX substring returns
/// the delimited portion; other `<esc>c` sequences are literal escapes.
fn similar_substring_to_posix(pat: &str, esc: Option<char>) -> alloc::string::String {
    let mut out = alloc::string::String::from("^");
    let mut opened = false;
    let mut iter = pat.chars();
    while let Some(c) = iter.next() {
        if Some(c) == esc {
            match iter.next() {
                Some('"') => {
                    // `<esc>"` toggles the capture group boundary.
                    if opened {
                        out.push(')');
                    } else {
                        out.push('(');
                        opened = true;
                    }
                }
                Some(next) => {
                    out.push('\\');
                    out.push(next);
                }
                None => out.push('\\'),
            }
            continue;
        }
        match c {
            // Lazy so the surrounding `%` yields to the captured portion, e.g.
            // `%#"[0-9]+#"%` over `abc123def` captures the full `123`.
            '%' => out.push_str(".*?"),
            '_' => out.push('.'),
            '[' | ']' | '(' | ')' | '|' | '+' | '*' | '?' | '{' | '}' => out.push(c),
            '.' | '^' | '$' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out.push('$');
    out
}

fn count_tsquery_nodes(ast: &spg_storage::TsQueryAst) -> i32 {
    use spg_storage::TsQueryAst as Q;
    match ast {
        Q::Term { .. } => 1,
        Q::Not(inner) => 1 + count_tsquery_nodes(inner),
        Q::And(l, r) | Q::Or(l, r) => 1 + count_tsquery_nodes(l) + count_tsquery_nodes(r),
        Q::Phrase { left, right, .. } => 1 + count_tsquery_nodes(left) + count_tsquery_nodes(right),
    }
}

/// v7.38 (read01 P6.31) — the GIN-indexable part of a tsquery, per PG's
/// querytree(): a NOT node is not indexable ("fake"); AND keeps whichever side
/// is indexable; OR is indexable only if BOTH sides are. `None` means the whole
/// query is non-indexable (PG prints "T").
fn querytree_indexable(ast: &spg_storage::TsQueryAst) -> Option<spg_storage::TsQueryAst> {
    use spg_storage::TsQueryAst as Q;
    match ast {
        Q::Term { .. } => Some(ast.clone()),
        Q::Not(_) => None,
        Q::And(l, r) => match (querytree_indexable(l), querytree_indexable(r)) {
            (Some(a), Some(b)) => {
                Some(Q::And(alloc::boxed::Box::new(a), alloc::boxed::Box::new(b)))
            }
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        },
        Q::Or(l, r) => match (querytree_indexable(l), querytree_indexable(r)) {
            (Some(a), Some(b)) => Some(Q::Or(alloc::boxed::Box::new(a), alloc::boxed::Box::new(b))),
            _ => None,
        },
        Q::Phrase {
            left,
            right,
            distance,
        } => match (querytree_indexable(left), querytree_indexable(right)) {
            (Some(a), Some(b)) => Some(Q::Phrase {
                left: alloc::boxed::Box::new(a),
                right: alloc::boxed::Box::new(b),
                distance: *distance,
            }),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        },
    }
}

/// bpchar functions that operate on the PADDED stored form. Everything
/// else sees bpchar through its text cast (trailing blanks stripped) —
/// PG resolves those calls to the text-argument builtin via an implicit
/// bpchar→text coercion, and that cast strips.
const BPCHAR_PADDED_FNS: &[&str] = &[
    "octet_length",
    "bit_length",
    "concat",
    "concat_ws",
    // format('%s', …) renders via the output function, keeping the pad
    // (differential-verified; quote_literal/replace/lpad/md5/… strip).
    "format",
    // Type introspection must see the bpchar value itself, not its
    // text-cast image.
    "pg_typeof",
];

/// v7.39 (round 408) — MySQL implicitly stringifies a numeric or temporal
/// scalar passed to a string function (`LOCATE(2, 12345)` searches "2" in
/// "12345"; `SUBSTRING_INDEX(123.456, '.', 1)` is "123"; a DATE becomes its
/// `YYYY-MM-DD` text). Returns the argument as text: borrowed for a real
/// string, coerced (owned) for the MySQL-stringifiable scalars, or None so
/// the caller keeps its PG type error. NULL is handled by the caller first.
/// v7.39 (round 468) — the integer a `substring` / `substr` / `mid`
/// position or length argument contributes.
///
/// `substr('abcdef','2')` answered NULL where PG answers `bcdef`, because a
/// TEXT argument reached the positional path and was refused. PG coerces
/// the unknown-typed literal to integer (whitespace and all — `' 2 '`
/// works) and raises `invalid input syntax for type integer` on anything
/// that is not one. Measured on PG18.
///
/// MySQL never raises here: it reads the longest LEADING integer and treats
/// the rest as zero, so `SUBSTR('abcdef','x')` is position 0 (the empty
/// string) and `SUBSTR('abcdef','2.7')` is position 2 — note that a numeric
/// `2.7` rounds to 3 there while the STRING '2.7' truncates to 2. Both
/// measured on MariaDB 11.
fn substring_position_arg(v: &Value<'_>, mysql: bool, what: &str) -> Result<i64, EvalError> {
    match v {
        Value::SmallInt(n) => return Ok(i64::from(*n)),
        Value::Int(n) => return Ok(i64::from(*n)),
        Value::BigInt(n) => return Ok(*n),
        _ => {}
    }
    if let Value::Text(t) = v {
        if mysql {
            return Ok(mysql_leading_int(t));
        }
        let trimmed = t.trim();
        if let Ok(n) = trimmed.parse::<i64>() {
            return Ok(n);
        }
        return Err(EvalError::TypeMismatch {
            detail: format!("invalid input syntax for type integer: {t:?}"),
        });
    }
    // MySQL reads a number out of anything it can render; PG keeps its
    // "start must be integer" refusal for the shapes that are not text.
    if mysql && let Some(text) = mysql_str_arg(v, true) {
        return Ok(mysql_leading_int(&text));
    }
    Err(EvalError::TypeMismatch {
        detail: format!(
            "substring() {what} must be integer, got {}",
            crate::conversions::pg_type_name_for_error_opt(v.data_type())
        ),
    })
}

/// The leading integer of a string, MySQL-style: optional sign, then digits,
/// stopping at the first character that is not one. Everything else is 0.
fn mysql_leading_int(s: &str) -> i64 {
    let t = s.trim_start();
    let (neg, rest) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let n: i64 = digits.parse().unwrap_or(0);
    if neg { -n } else { n }
}

fn mysql_str_arg<'a>(v: &'a Value<'_>, mysql: bool) -> Option<Cow<'a, str>> {
    match v {
        Value::Text(s) => Some(Cow::Borrowed(s.as_ref())),
        _ if mysql
            && matches!(
                v,
                Value::SmallInt(_)
                    | Value::Int(_)
                    | Value::BigInt(_)
                    | Value::Numeric { .. }
                    | Value::NumericBig(_)
                    | Value::Float(_)
                    | Value::Real(_)
                    | Value::Date(_)
                    | Value::Time(_)
                    | Value::Timestamp(_)
            ) =>
        {
            Some(Cow::Owned(crate::eval::values::value_to_text(v)))
        }
        _ => None,
    }
}

/// v7.39 (round 408) — MySQL's `FIELD` compares as strings only when every
/// argument is a string; if any is a number it compares them all as DOUBLE
/// (`FIELD(2, 'a', '2')` is 2 because 2.0 == 2.0, and 'a' reads as 0.0).
/// Reads a value's MySQL double value: numbers directly, a string via its
/// leading-numeric prefix, NULL / non-numeric as None.
fn mysql_field_f64(v: &Value<'_>) -> Option<f64> {
    match v {
        Value::Null => None,
        Value::Text(s) => Some(crate::eval::mysql_leading_number(s.as_ref())),
        other => value_to_f64(other),
    }
}

/// v7.39 (round 414) — MySQL implicitly reads a numeric integer as a DATE
/// or TIMESTAMP when the digit shape matches one of its canonical forms:
///   * 8 digits YYYYMMDD → DATE
///   * 6 digits YYMMDD    → DATE (YY < 70 → 20YY, else 19YY, per MariaDB)
///   * 14 digits YYYYMMDDHHMMSS → TIMESTAMP
///   * 12 digits YYMMDDHHMMSS   → TIMESTAMP (same YY rule)
/// Everything else (including negative numbers or an unrecognised shape)
/// returns None so the caller can keep its PG type error / MariaDB NULL.
fn mysql_int_as_temporal(n: i64) -> Option<Value<'static>> {
    if n < 0 {
        return None;
    }
    let (y, mo, d, hh, mm, ss, ts) = match n {
        // 8-digit YYYYMMDD (DATE)
        10_000_000..=99_999_999 => (
            (n / 10_000) as i32,
            ((n / 100) % 100) as u32,
            (n % 100) as u32,
            0,
            0,
            0,
            false,
        ),
        // 6-digit YYMMDD (DATE)
        100_000..=999_999 => {
            let yy = (n / 10_000) as i32;
            let y = if yy < 70 { 2000 + yy } else { 1900 + yy };
            (
                y,
                ((n / 100) % 100) as u32,
                (n % 100) as u32,
                0,
                0,
                0,
                false,
            )
        }
        // 14-digit YYYYMMDDHHMMSS (TIMESTAMP)
        10_000_000_000_000..=99_999_999_999_999 => (
            (n / 10_000_000_000) as i32,
            ((n / 100_000_000) % 100) as u32,
            ((n / 1_000_000) % 100) as u32,
            ((n / 10_000) % 100) as u32,
            ((n / 100) % 100) as u32,
            (n % 100) as u32,
            true,
        ),
        // 12-digit YYMMDDHHMMSS (TIMESTAMP)
        100_000_000_000..=999_999_999_999 => {
            let yy = (n / 10_000_000_000) as i32;
            let y = if yy < 70 { 2000 + yy } else { 1900 + yy };
            (
                y,
                ((n / 100_000_000) % 100) as u32,
                ((n / 1_000_000) % 100) as u32,
                ((n / 10_000) % 100) as u32,
                ((n / 100) % 100) as u32,
                (n % 100) as u32,
                true,
            )
        }
        _ => return None,
    };
    if ts {
        let text = alloc::format!("{y:04}-{mo:02}-{d:02} {hh:02}:{mm:02}:{ss:02}");
        crate::eval::parse_timestamp_literal(&text).map(Value::Timestamp)
    } else {
        let text = alloc::format!("{y:04}-{mo:02}-{d:02}");
        crate::eval::parse_date_literal(&text).map(Value::Date)
    }
}

/// v7.39 (round 418) — read a value as a DATETIME (epoch micros), or None
/// when it is not one. A bare TIME string (`'10:00:00'`) is deliberately NOT
/// a datetime — MySQL's ADDTIME / TIMEDIFF branch on exactly this
/// distinction. Requires a `-` in a text operand so a time never reaches the
/// timestamp parser.
fn mysql_datetime_us(v: &Value<'_>) -> Option<i64> {
    match v {
        Value::Timestamp(us) => Some(*us),
        Value::Date(d) => i64::from(*d).checked_mul(86_400_000_000),
        Value::Text(s) if s.contains('-') => {
            crate::eval::parse_timestamp_literal(s).or_else(|| {
                crate::eval::parse_date_literal(s)
                    .and_then(|d| i64::from(d).checked_mul(86_400_000_000))
            })
        }
        _ => None,
    }
}

/// v7.39 (round 418) — MySQL DATETIME rendering: `YYYY-MM-DD HH:MM:SS`, with
/// a `.ffffff` tail — padded to SIX digits — only when the value carries a
/// sub-second part. PG's `format_timestamp` trims trailing zeros
/// (`…01.5`), where MariaDB pads (`…01.500000`), so ADDTIME / SUBTIME /
/// TIMESTAMP(d, t) get their own renderer rather than the shared one.
fn format_datetime_us(us: i64) -> alloc::string::String {
    let days = us.div_euclid(86_400_000_000);
    let tod = us.rem_euclid(86_400_000_000);
    let date = i32::try_from(days).map_or_else(
        |_| alloc::string::String::from("0000-00-00"),
        crate::eval::format_date,
    );
    let hh = tod / 3_600_000_000;
    let mi = (tod / 60_000_000) % 60;
    let ss = (tod / 1_000_000) % 60;
    let frac = tod % 1_000_000;
    if frac == 0 {
        alloc::format!("{date} {hh:02}:{mi:02}:{ss:02}")
    } else {
        alloc::format!("{date} {hh:02}:{mi:02}:{ss:02}.{frac:06}")
    }
}

/// v7.39 (round 418) — read a MySQL TIME operand as signed microseconds.
/// Accepts `[-]HH:MM[:SS[.ffffff]]` text (hours may exceed 24) and a stored
/// TIME value. `None` for anything else.
fn mysql_time_operand_us(v: &Value<'_>) -> Option<i64> {
    match v {
        Value::Time(us) => Some(*us),
        Value::Text(s) => {
            let s = s.trim();
            let (neg, body) = match s.strip_prefix('-') {
                Some(rest) => (true, rest),
                None => (false, s),
            };
            let mut parts = body.split(':');
            let h: i64 = parts.next()?.parse().ok()?;
            let m: i64 = parts.next().unwrap_or("0").parse().ok()?;
            let sec_part = parts.next().unwrap_or("0");
            let (sec_s, frac_s) = sec_part.split_once('.').unwrap_or((sec_part, ""));
            let sec: i64 = sec_s.parse().ok()?;
            let mut frac = alloc::string::String::from(frac_s);
            while frac.len() < 6 {
                frac.push('0');
            }
            frac.truncate(6);
            let micros: i64 = frac.parse().ok()?;
            let total = h * 3_600_000_000 + m * 60_000_000 + sec * 1_000_000 + micros;
            Some(if neg { -total } else { total })
        }
        _ => None,
    }
}

/// v7.39 (round 414) — for each date-family function, the argument positions
/// where MySQL reads a plain integer as a DATE / TIMESTAMP (per its YYYYMMDD
/// / YYMMDD / YYYYMMDDHHMMSS / YYMMDDHHMMSS shape). Anything absent from this
/// table keeps its int semantics: WEEK's 2nd arg is a MODE, TIMESTAMPADD's
/// 3rd arg is a COUNT, FROM_UNIXTIME's arg is UNIX SECONDS — never dates.
/// UNIX_TIMESTAMP is intentionally omitted (its int arg is ambiguous —
/// MariaDB itself doesn't fully commit either way).
fn date_int_coerce_positions(name: &str) -> Option<&'static [usize]> {
    Some(match name {
        // Single-date-arg fns: position 0.
        "date" | "date_add" | "date_sub" | "adddate" | "subdate" | "year" | "month" | "day"
        | "dayofmonth" | "dayofyear" | "dayofweek" | "weekday" | "dayname" | "monthname"
        | "quarter" | "week" | "weekofyear" | "yearweek" | "hour" | "minute" | "second"
        | "microsecond" | "date_format" | "time_format" | "timestamp" | "last_day" | "to_days"
        | "to_seconds" | "addtime" | "subtime" => &[0],
        // Two-date-arg fns: positions 0 and 1.
        "datediff" | "timediff" => &[0, 1],
        // TIMESTAMPDIFF / TIMESTAMPADD: unit at position 0; position 2 is
        // the date (COUNT at position 1 is an integer, don't touch it).
        "timestampdiff" => &[1, 2],
        "timestampadd" => &[2],
        _ => return None,
    })
}

/// v7.39 (round 517) — PG's packed type modifier for a type name, as
/// `to_regtypemod` reports it: a length becomes `len + 4`, a numeric's
/// precision and scale become `(p << 16) | s` and then `+ 4`, a type with no
/// modifier is -1, and a name that is not a type is NULL.
fn type_modifier_of(spec: &str) -> Value<'static> {
    let t = spec.trim();
    let Some((base, rest)) = t.split_once('(') else {
        return match crate::conversions::regtype_canonical_name(t) {
            Some(_) => Value::Int(-1),
            None => Value::Null,
        };
    };
    if crate::conversions::regtype_canonical_name(base.trim()).is_none() {
        return Value::Null;
    }
    let Some(inner) = rest.strip_suffix(')') else {
        return Value::Null;
    };
    let nums: alloc::vec::Vec<i64> = inner
        .split(',')
        .filter_map(|n| n.trim().parse::<i64>().ok())
        .collect();
    match nums.as_slice() {
        [len] => Value::Int((*len + 4) as i32),
        [p, s] => Value::Int((((*p << 16) | *s) + 4) as i32),
        _ => Value::Null,
    }
}

/// v7.39 (round 518) — PG's encoding table, the subset SPG can name. The
/// numbers are PG's own `pg_enc` ordinals.
const PG_ENCODINGS: &[(i32, &str)] = &[
    (0, "SQL_ASCII"),
    (1, "EUC_JP"),
    (2, "EUC_CN"),
    (3, "EUC_KR"),
    (4, "EUC_TW"),
    (5, "EUC_JIS_2004"),
    (6, "UTF8"),
    (7, "MULE_INTERNAL"),
    (8, "LATIN1"),
    (9, "LATIN2"),
    (10, "LATIN3"),
    (11, "LATIN4"),
    (12, "LATIN5"),
    (13, "LATIN6"),
    (14, "LATIN7"),
    (15, "LATIN8"),
    (16, "LATIN9"),
    (17, "LATIN10"),
    (18, "WIN1256"),
    (19, "WIN1258"),
    (20, "WIN866"),
    (21, "WIN874"),
    (22, "KOI8R"),
    (23, "WIN1251"),
    (24, "WIN1252"),
    (25, "ISO_8859_5"),
    (26, "ISO_8859_6"),
    (27, "ISO_8859_7"),
    (28, "ISO_8859_8"),
    (29, "WIN1250"),
    (30, "WIN1253"),
    (31, "WIN1254"),
    (32, "WIN1255"),
    (33, "WIN1257"),
    (34, "KOI8U"),
];

/// v7.39 (round 518) — does this oid name anything SPG carries? The
/// visibility probes need it: PG looks the object up before answering, and
/// answers NULL when there is nothing to look at.
fn oid_names_something(oid: i64, ctx: &EvalContext<'_>) -> bool {
    if oid <= 0 {
        return false;
    }
    // Built-in type / function / collation oids live below the user band.
    if oid < 16_384 {
        return crate::system_catalog::PG_PROC_FUNCS.iter().any(|(o, ..)| *o == oid)
            || (100..=1000).contains(&oid)
            // The built-in TYPE oids: PG assigns them all below 10000, and
            // `pg_type_oid` is the mapping SPG already keeps.
            || crate::system_catalog::builtin_type_oid_exists(oid);
    }
    ctx.catalog
        .is_some_and(|c| crate::system_catalog::relation_name_for_oid(c, oid).is_some())
}

/// v7.39 (round 625, S05b/F29) — the string functions that took ANY value
/// and stringified it.
///
/// `btrim(1)` answered `1`. PG has no `btrim(integer)`, so it says the
/// function does not exist — and that is not pedantry: a query that meant to
/// trim a text column and got handed an integer one silently produced a
/// number where the author expected trimmed text. Enumerated over fourteen
/// functions x eight non-text types, SPG accepted **112** calls PG rejects.
///
/// Only the FIRST argument is checked, which is where the string goes in
/// every one of them, and only in PG dialect: MariaDB accepts every one of
/// these (`LTRIM(1)` -> `1`, `LPAD(1,5,0)` -> `00001`, measured), and SPG is
/// a drop-in for both.
///
/// The other half of the family — upper, lower, md5, initcap, reverse,
/// ascii, length — already refused, which is why this list is not simply
/// "the string functions".
const TEXT_FIRST_ARG_FNS: &[&str] = &[
    "btrim",
    "left",
    "lpad",
    "ltrim",
    "quote_ident",
    "repeat",
    "replace",
    "right",
    "rpad",
    "rtrim",
    "split_part",
    "strpos",
    "translate",
    "trim",
];

/// v7.39 (round 627, S05b/F29) — `char_length` is not `length`.
///
/// They share an arm here, and PG does not share the signatures: `length`
/// takes bytea and bit strings (it counts octets / bits), `char_length`
/// takes only the character types. SPG answered `char_length(bytea)`,
/// `char_length(B'01')`, `char_length(varbit)` and `char_length(tsvector)`
/// — four measured shapes PG refuses while it accepts every one of them
/// under `length`. A deny list of what PG was measured to refuse, so the
/// character types it does take cannot be caught by it.
fn reject_non_character_length_arg(name: &str, args: &[Value<'_>]) -> Result<(), EvalError> {
    let Some(first) = args.first() else {
        return Ok(());
    };
    let denied = matches!(
        first.data_type(),
        Some(
            spg_storage::DataType::Bytes
                | spg_storage::DataType::Bit(_)
                | spg_storage::DataType::BitVarying(_)
                | spg_storage::DataType::TsVector
        )
    );
    if !denied {
        return Ok(());
    }
    Err(EvalError::TypeMismatch {
        detail: alloc::format!(
            "function {name}({}) does not exist",
            crate::conversions::pg_type_name_for_error_opt(first.data_type())
        ),
    })
}

fn reject_non_text_first_arg(name: &str, args: &[Value<'_>]) -> Result<(), EvalError> {
    let Some(first) = args.first() else {
        return Ok(());
    };
    // NULL carries no type — PG resolves `btrim(NULL)` through unknown and
    // answers NULL, so it must reach the arm that does.
    if matches!(first, Value::Text(_) | Value::Null) {
        return Ok(());
    }
    // v7.39 (round 625) — some of them have a bytea overload in PG and the
    // rest do not, measured: `btrim(bytea, bytea)`, `ltrim`, `rtrim` and
    // `trim(bytea FROM bytea)` all answer, while `left(bytea, integer)`,
    // `repeat`, `replace` and `split_part` say the function does not exist.
    // All four bytea forms are TWO-argument; the one-argument `btrim(bytea)`
    // PG rejects like the rest. The first cut of this guard refused every
    // one and took the working bytea forms with it.
    //
    // `strpos` is here for a different reason: PG's bytea entry point is
    // `position(bytea IN bytea)`, which SPG desugars to strpos, so refusing
    // bytea here would break a shape that works. The cost is that a direct
    // `strpos(bytea, bytea)` — which PG refuses — is accepted; refusing a
    // working `position` to catch that would be the worse trade.
    const BYTEA_TWO_ARG: &[&str] = &["btrim", "ltrim", "rtrim", "trim"];
    if matches!(first, Value::Bytes(_)) && args.len() == 2 && BYTEA_TWO_ARG.contains(&name) {
        return Ok(());
    }
    // `position(x IN y)` is PG's entry point for the non-text haystacks —
    // bytea, bit and bit varying all answer — and SPG desugars it to strpos,
    // so the type reaching this guard is the haystack's. Refusing them here
    // would break `position(B'11' IN B'0110')`, which works and which the
    // cast differential pins. The cost is that a DIRECT `strpos(bytea,
    // bytea)` is accepted where PG refuses it; the desugaring has already
    // lost which spelling was written.
    if name == "strpos"
        && args.len() == 2
        && matches!(first, Value::Bytes(_) | Value::BitString { .. })
    {
        return Ok(());
    }
    let types = args
        .iter()
        .map(|a| crate::conversions::pg_type_name_for_error_opt(a.data_type()))
        .collect::<alloc::vec::Vec<_>>()
        .join(", ");
    // PG resolves `trim` to `pg_catalog.btrim` and names it that way.
    let shown = if name == "trim" {
        "pg_catalog.btrim"
    } else {
        name
    };
    Err(EvalError::TypeMismatch {
        detail: alloc::format!("function {shown}({types}) does not exist"),
    })
}

/// v7.39.2 — the argument types of a call, PostgreSQL's own names,
/// comma-joined; `unknown` for a bare literal that carries no type.
///
/// SPG wrote its own arithmetic at every wrong-arity site — `lower()
/// takes 1 arg, got 0`, 339 of them across ten files — and neither
/// engine says that. What each says is in `EvalError::WrongArity`.
/// v7.39.3 — the error for a call whose ARGUMENT COUNT no overload
/// accepts.
///
/// PostgreSQL 18.6 answers `function lower(integer) does not exist`
/// whether the count or the types are wrong — both measured — but the
/// MySQL wire numbers the two apart (1582 `Incorrect parameter count`
/// against 1305 for a name it does not know), so only a COUNT raises
/// this. A right-count call with wrong types keeps whatever error its
/// own guard gives.
pub(crate) fn wrong_arity(name: &str, args: &[Value<'_>]) -> EvalError {
    EvalError::WrongArity {
        name: alloc::string::String::from(name),
        types: arg_type_list(args),
    }
}

/// 9.0.0 — the threshold a pg_trgm operator compares its score against.
/// PG keeps one per family, settable with `SET`; the defaults are the ones
/// measured on PG 18.6 (0.3 / 0.6 / 0.5).
fn trgm_threshold(ctx: &EvalContext<'_>, op: &str) -> f32 {
    let (guc, default) = if op.starts_with("strict_word") {
        ("pg_trgm.strict_word_similarity_threshold", 0.5)
    } else if op.starts_with("word") {
        ("pg_trgm.word_similarity_threshold", 0.6)
    } else {
        ("pg_trgm.similarity_threshold", 0.3)
    };
    ctx.session_gucs
        .and_then(|g| g.get(guc))
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(default)
}

pub(crate) fn arg_type_list(args: &[Value<'_>]) -> alloc::string::String {
    args.iter()
        .map(|a| crate::conversions::pg_type_name_for_error_opt(a.data_type()))
        .collect::<alloc::vec::Vec<_>>()
        .join(", ")
}

/// v7.39 (round 704) — the sentence PG18 gives `substring(42 FROM 1)`:
/// `function pg_catalog.substring(integer, integer, integer) does not
/// exist` — the missing OVERLOAD, with the signature spelled out and the
/// `pg_catalog` prefix its resolution adds (the same rendering `trim` →
/// `pg_catalog.btrim` already follows). SPG's old sentence
/// ("substring() needs text or bytea, got integer") described the same
/// fact in its own words, which no tool matching PG's shape recognises.
fn substring_no_overload(args: &[Value<'_>]) -> EvalError {
    let sig: alloc::vec::Vec<alloc::string::String> = args
        .iter()
        .map(|a| {
            a.data_type().map_or_else(
                || alloc::string::String::from("unknown"),
                crate::conversions::pg_type_name_for_error,
            )
        })
        .collect();
    EvalError::TypeMismatch {
        detail: format!(
            "function pg_catalog.substring({}) does not exist",
            sig.join(", ")
        ),
    }
}

fn apply_function_dispatch(
    name: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    // v7.39 (round 414) — MySQL reads a plain integer (YYYYMMDD / YYMMDD /
    // YYYYMMDDHHMMSS / YYMMDDHHMMSS) as a DATE / TIMESTAMP when a date-family
    // function sees one; an unrecognised shape (`DATE(202005)`, `YEAR(69)`)
    // returns NULL. Only the positions listed in `date_int_coerce_positions`
    // participate — WEEK's mode arg, TIMESTAMPADD's count, FROM_UNIXTIME's
    // seconds are never dates. We re-dispatch only when at least one arg was
    // actually replaced, so a call whose date positions carry non-int values
    // (e.g. `WEEK('2020-01-01', 0)`) falls straight through unchanged.
    if ctx.mysql_dialect
        && let Some(date_positions) = date_int_coerce_positions(name)
    {
        let mut any_int_at_date_pos = false;
        for &p in date_positions {
            if let Some(a) = args.get(p)
                && matches!(a, Value::SmallInt(_) | Value::Int(_) | Value::BigInt(_))
            {
                any_int_at_date_pos = true;
                break;
            }
        }
        if any_int_at_date_pos {
            let mut coerced: alloc::vec::Vec<Value<'_>> =
                alloc::vec::Vec::with_capacity(args.len());
            for (i, a) in args.iter().enumerate() {
                if !date_positions.contains(&i) {
                    coerced.push(a.clone());
                    continue;
                }
                let (was_int, replaced) = match a {
                    Value::SmallInt(n) => (true, mysql_int_as_temporal(i64::from(*n))),
                    Value::Int(n) => (true, mysql_int_as_temporal(i64::from(*n))),
                    Value::BigInt(n) => (true, mysql_int_as_temporal(*n)),
                    _ => (false, None),
                };
                if was_int {
                    match replaced {
                        Some(v) => coerced.push(v),
                        // An integer at a date position with no MySQL shape
                        // → NULL, the MariaDB reading (`DATE(202005)`).
                        None => return Ok(Value::Null),
                    }
                } else {
                    coerced.push(a.clone());
                }
            }
            return apply_function_dispatch(name, &coerced, ctx);
        }
    }
    // v7.39 (bpchar epic) — normalise bpchar arguments to stripped text
    // before dispatch so every text builtin (upper / substring / position /
    // length / …) accepts CHAR(n) without a per-function arm. The padded
    // whitelist keeps the stored form where PG does.
    if args.iter().any(|a| matches!(a, Value::BpChar(_))) && !BPCHAR_PADDED_FNS.contains(&name) {
        let stripped: alloc::vec::Vec<Value<'_>> = args
            .iter()
            .map(|a| match a {
                Value::BpChar(s) => Value::text(s.trim_end_matches(' ').to_string()),
                other => other.clone(),
            })
            .collect();
        return apply_function_dispatch(name, &stripped, ctx);
    }
    // v7.39 (round 625, S05b/F29) — after the bpchar normalisation above, so
    // a CHAR(n) argument is already Text and still passes.
    if !ctx.mysql_dialect && TEXT_FIRST_ARG_FNS.contains(&name) {
        reject_non_text_first_arg(name, args)?;
    }
    if !ctx.mysql_dialect && matches!(name, "char_length" | "character_length") {
        reject_non_character_length_arg(name, args)?;
    }
    // v7.39 (round 254) — NUMERIC specials (NaN / ±Infinity) reach the
    // scalar math family through one shared table instead of each arm
    // rebuilding its result with `kind: Finite` (which silently
    // collapsed a special to the canonical mantissa 0). Runs before the
    // coercion pass below: a special is already typed, so there is
    // nothing to resolve.
    if let Some(result) = crate::numeric::special_math(name, args) {
        return result;
    }
    // v7.38 (read01 sweep) — PG resolves an unknown-type string literal in a
    // numeric function's argument to numeric (`abs('-7')`, `sqrt('16')`,
    // `round('3.567', 2)`). For the single-numeric-first-argument math
    // functions, coerce a Text arg[0] that parses as a number and re-dispatch;
    // a non-numeric string falls through to the normal type error unchanged.
    // `trunc` is intentionally excluded: PG leaves `trunc('unknown')` ambiguous
    // ("function trunc(unknown) is not unique"), so SPG lets it error too.
    // v7.38 (read01, T16) — coerce an unknown-type string literal in ANY
    // argument position to the parameter's type, per a small registry. `N`
    // coerces a Text arg to numeric, `I` to integer, `.` leaves it. Ambiguous
    // names (`trunc`, `mod`, `div`) are omitted so they error like PG.
    #[derive(Clone, Copy)]
    enum Co {
        N,
        I,
        F,
    }
    let spec: Option<&[Option<Co>]> = match name {
        "abs" | "sign" | "ceil" | "ceiling" | "floor" | "exp" | "ln" => Some(&[Some(Co::N)]),
        // v7.38 (read01, C4) — sqrt/cbrt over an unknown-string arg resolve to
        // the double overload in PG (`sqrt('16')` → double `4`, not numeric
        // `4.0000…`), so coerce to float; a genuinely numeric-typed arg still
        // reaches sqrt's numeric path.
        "sqrt" | "cbrt" => Some(&[Some(Co::F)]),
        "round" => Some(&[Some(Co::N), Some(Co::I)]),
        // power/log with unknown-string args resolve to double in PG (the result
        // is `8`, not numeric `8.0000…`), so coerce to float.
        "power" | "pow" | "log" => Some(&[Some(Co::F), Some(Co::F)]),
        "left" | "right" | "repeat" => Some(&[None, Some(Co::I)]),
        "lpad" | "rpad" => Some(&[None, Some(Co::I), None]),
        _ => None,
    };
    if let Some(spec) = spec {
        let mut new_args: alloc::vec::Vec<Value> = args.to_vec();
        let mut changed = false;
        for (i, arg) in args.iter().enumerate() {
            if let (Value::Text(s), Some(co)) = (arg, spec.get(i).copied().flatten()) {
                let target = match co {
                    Co::N => spg_storage::DataType::Numeric {
                        precision: 0,
                        scale: 0,
                    },
                    Co::I => spg_storage::DataType::Int,
                    Co::F => spg_storage::DataType::Float,
                };
                if let Ok(coerced) =
                    crate::conversions::coerce_value(Value::text(s.as_ref()), target, "", 0)
                {
                    new_args[i] = coerced;
                    changed = true;
                }
            }
        }
        if changed {
            return apply_function_dispatch(name, &new_args, ctx);
        }
    }
    match name {
        // v7.38 P0 元机制 A — SQL-facing handles for the injection
        // points framework. Tests call these to attach an action
        // (`wait` / `error[:msg]` / `notice[:msg]`) to a registered
        // point, wake parked threads, or detach. Release builds
        // (feature off) reject the calls outright so a production
        // SPG can't be coerced into deadlocking.
        "spg_injection_attach" => spg_injection_attach(args),
        "spg_injection_wakeup" => spg_injection_wakeup(args),
        "spg_injection_detach" => spg_injection_detach(args),
        "spg_injection_notice_count" => spg_injection_notice_count(args),
        // v7.17.0 Phase 1.1 — SEQUENCE accessor functions.
        "nextval" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("nextval"), types: arg_type_list(args) });
            }
            let seq_name = match &args[0] {
                Value::Text(s) => s.to_string(),
                Value::Null => return Ok(Value::Null),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "nextval() argument must be TEXT, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let resolver = ctx
                .sequence_resolver
                .ok_or_else(|| EvalError::TypeMismatch {
                    detail: "nextval() requires a sequence resolver (read-only context)".into(),
                })?;
            let v = resolver(SequenceOp::Next(seq_name))?;
            Ok(Value::BigInt(v))
        }
        "currval" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("currval"), types: arg_type_list(args) });
            }
            let seq_name = match &args[0] {
                Value::Text(s) => s.to_string(),
                Value::Null => return Ok(Value::Null),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "currval() argument must be TEXT, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let resolver = ctx
                .sequence_resolver
                .ok_or_else(|| EvalError::TypeMismatch {
                    detail: "currval() requires a sequence resolver (read-only context)".into(),
                })?;
            let v = resolver(SequenceOp::Curr(seq_name))?;
            Ok(Value::BigInt(v))
        }
        "setval" => {
            if args.len() != 2 && args.len() != 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("setval"), types: arg_type_list(args) });
            }
            let seq_name = match &args[0] {
                Value::Text(s) => s.to_string(),
                Value::Null => return Ok(Value::Null),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "setval() name argument must be TEXT, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let value = match &args[1] {
                Value::SmallInt(n) => i64::from(*n),
                Value::Int(n) => i64::from(*n),
                Value::BigInt(n) => *n,
                Value::Null => return Ok(Value::Null),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "setval() value argument must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let is_called = if args.len() == 3 {
                match &args[2] {
                    Value::Bool(b) => *b,
                    Value::Null => return Ok(Value::Null),
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: format!(
                                "setval() is_called argument must be BOOL, got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                }
            } else {
                true
            };
            let resolver = ctx
                .sequence_resolver
                .ok_or_else(|| EvalError::TypeMismatch {
                    detail: "setval() requires a sequence resolver (read-only context)".into(),
                })?;
            let v = resolver(SequenceOp::Set {
                name: seq_name,
                value,
                is_called,
            })?;
            Ok(Value::BigInt(v))
        }
        // v7.22 (round-13) — char_length / character_length are the
        // SQL-standard spellings PG accepts everywhere; pg_dump
        // CHECK predicates carry them verbatim.
        // v7.39 (round 510) — `length(bytea, encoding)` reads the bytes in
        // the named encoding and counts CHARACTERS, which is why it takes an
        // encoding at all. SPG stores text as UTF-8 and only accepts UTF-8
        // here; another encoding name says so rather than counting wrong.
        "length" if args.len() == 2 => match (&args[0], &args[1]) {
            (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
            (Value::Bytes(b), enc) => {
                let enc_name = crate::eval::value_to_text(enc);
                if !enc_name.eq_ignore_ascii_case("UTF8")
                    && !enc_name.eq_ignore_ascii_case("UTF-8")
                {
                    return Err(EvalError::TypeMismatch {
                        detail: format!("length(): encoding {enc_name:?} is not supported"),
                    });
                }
                match core::str::from_utf8(b) {
                    Ok(t) => Ok(Value::Int(t.chars().count() as i32)),
                    Err(_) => Err(EvalError::TypeMismatch {
                        detail: "invalid byte sequence for encoding \"UTF8\"".into(),
                    }),
                }
            }
            (other, _) => Err(EvalError::TypeMismatch {
                detail: format!(
                    "length() with an encoding takes bytea, got {}",
                    crate::conversions::pg_type_name_for_error_opt(other.data_type())
                ),
            }),
        },
        "length" | "char_length" | "character_length" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // Geometric `length(lseg)` — the segment's Euclidean length.
                Value::Lseg(a, b) => {
                    let (dx, dy) = (b.x - a.x, b.y - a.y);
                    Ok(Value::Float(f64_sqrt(dx * dx + dy * dy)))
                }
                // `length(path)` — total length of the polyline; a closed path
                // adds the wrap-around segment (last -> first).
                Value::Path { points, closed } => {
                    let seg = |a: &spg_storage::Point2D, b: &spg_storage::Point2D| {
                        let (dx, dy) = (b.x - a.x, b.y - a.y);
                        f64_sqrt(dx * dx + dy * dy)
                    };
                    let mut total = 0.0;
                    for w in points.windows(2) {
                        total += seg(&w[0], &w[1]);
                    }
                    if *closed && points.len() >= 2 {
                        total += seg(&points[points.len() - 1], &points[0]);
                    }
                    Ok(Value::Float(total))
                }
                // v7.38 (read01, T11) — bpchar length ignores trailing blanks.
                Value::BpChar(s) => {
                    let t = s.trim_end_matches(' ');
                    Ok(Value::Int(i32::try_from(t.chars().count()).unwrap_or(i32::MAX)))
                }
                Value::Text(s) => {
                    // v7.36 (perf — mailrs Ask 1) — ASCII fast path.
                    // `s.is_ascii()` is SIMD-vectorised; for the 1 KB
                    // ASCII bodies in the storage / contact baselines
                    // it's ~50 ns vs the 1 µs `s.chars().count()`
                    // walk. PG `length(text)` returns character count,
                    // which equals byte count when ASCII.
                    //
                    // v7.39 (round 348, M3) — except that MySQL's LENGTH
                    // counts BYTES: MariaDB 11 answers 6 for 'héllo' and 9
                    // for '日本語' where PG answers 5 and 3 (measured).
                    // SPG answered PG's number on a MySQL session, so a
                    // length check over multi-byte data was quietly short —
                    // no error, just a smaller number than the client's
                    // own database gives. CHAR_LENGTH is the character
                    // count in BOTH dialects and is untouched.
                    let bytes = ctx.mysql_dialect && name == "length";
                    let n = if bytes || s.is_ascii() {
                        i32::try_from(s.len()).unwrap_or(i32::MAX)
                    } else {
                        i32::try_from(s.chars().count()).unwrap_or(i32::MAX)
                    };
                    Ok(Value::Int(n))
                }
                // v7.10.4 — PG semantics: length(bytea) returns
                // byte count (= octet_length). Without this branch
                // mailrs's INSERT … SELECT length(body) … against a
                // BYTEA column would type-mismatch.
                Value::Bytes(b) => {
                    let n = i32::try_from(b.len()).unwrap_or(i32::MAX);
                    Ok(Value::Int(n))
                }
                // PG length(bit) is the number of bits.
                Value::BitString { nbits, .. } => {
                    Ok(Value::Int(i32::try_from(*nbits).unwrap_or(i32::MAX)))
                }
                // PG length(tsvector) is the number of lexemes.
                Value::TsVector(lexemes) => {
                    Ok(Value::Int(i32::try_from(lexemes.len()).unwrap_or(i32::MAX)))
                }
                // v7.39 (round 348, M3) — MySQL applies LENGTH to a number
                // through its string form (`LENGTH(12345)` is 5, measured);
                // PG refuses it (`function length(integer) does not exist`),
                // and SPG refused it in both.
                other if ctx.mysql_dialect => {
                    let text = crate::eval::values::value_to_text(other);
                    Ok(Value::Int(i32::try_from(text.len()).unwrap_or(i32::MAX)))
                }
                // v7.39 (round 348, M3) — PG's own wording for a type it has
                // no `length` for. SPG printed `length() needs text or
                // bytea, got Some(Int)` — a Rust Debug of an internal
                // shape, the same leak round 346 cleaned out of NOT.
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "function {name}({}) does not exist",
                        crate::eval::strings::pg_typeof_name(other)
                    ),
                }),
            }
        }
        // v7.10.4 — `OCTET_LENGTH(x)` returns byte count for both
        // TEXT (UTF-8 byte length) and BYTEA. PG-spec name; aliases
        // to length() for bytea by design.
        "octet_length" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("octet_length"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Text(s) => {
                    let n = i32::try_from(s.len()).unwrap_or(i32::MAX);
                    Ok(Value::Int(n))
                }
                // v7.39 (bpchar epic) — octet_length counts the PADDED
                // stored form (octet_length('ab'::char(5)) = 5).
                Value::BpChar(s) => {
                    let n = i32::try_from(s.len()).unwrap_or(i32::MAX);
                    Ok(Value::Int(n))
                }
                Value::Bytes(b) => {
                    let n = i32::try_from(b.len()).unwrap_or(i32::MAX);
                    Ok(Value::Int(n))
                }
                // v7.39 (read01 varbit.c) — octet_length(bit) counts the
                // packed bytes (ceil(nbits/8)).
                Value::BitString { nbits, .. } => {
                    Ok(Value::Int(nbits.div_ceil(8) as i32))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "octet_length() needs text or bytea, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — SQL:2003 OVERLAY(string PLACING
        // replacement FROM start [FOR length]). Splices `replacement`
        // into `string` at 1-based `start`, replacing `length` chars
        // (or replacement.len() chars if `length` is omitted).
        //
        // Real implementation, multi-byte-safe via chars().
        "overlay" => {
            if args.len() < 3 || args.len() > 4 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("overlay"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            // v7.39 (read01 varbit.c) — overlay(bit PLACING bit FROM n
            // [FOR len]) splices at the bit level.
            if let (
                Value::BitString { nbits: sn, bytes: sb },
                Value::BitString { nbits: rn, bytes: rb },
            ) = (&args[0], &args[1])
            {
                let int_of = |v: &Value<'_>| -> Option<i64> {
                    match v {
                        Value::Int(n) => Some(i64::from(*n)),
                        Value::BigInt(n) => Some(*n),
                        Value::SmallInt(n) => Some(i64::from(*n)),
                        _ => None,
                    }
                };
                let Some(start) = int_of(&args[2]) else {
                    return Err(EvalError::TypeMismatch {
                        detail: "overlay(): start must be integer".into(),
                    });
                };
                let for_len = match args.get(3) {
                    None => i64::from(*rn),
                    Some(v) => int_of(v).ok_or_else(|| EvalError::TypeMismatch {
                        detail: "overlay(): length must be integer".into(),
                    })?,
                };
                let bit_at = |bytes: &[u8], i: usize| bytes[i / 8] & (0x80 >> (i % 8)) != 0;
                let mut bits: alloc::vec::Vec<bool> = alloc::vec::Vec::new();
                let s0 = ((start - 1).max(0) as usize).min(*sn as usize);
                let after = (s0 + for_len.max(0) as usize).min(*sn as usize);
                for i in 0..s0 {
                    bits.push(bit_at(sb, i));
                }
                for i in 0..*rn as usize {
                    bits.push(bit_at(rb, i));
                }
                for i in after..*sn as usize {
                    bits.push(bit_at(sb, i));
                }
                let nbits = bits.len() as u32;
                let mut out = alloc::vec![0u8; bits.len().div_ceil(8)];
                for (i, b) in bits.iter().enumerate() {
                    if *b {
                        out[i / 8] |= 0x80 >> (i % 8);
                    }
                }
                return Ok(Value::BitString {
                    nbits,
                    bytes: alloc::borrow::Cow::Owned(out),
                });
            }
            // v7.39 (read01 varlena.c part 2) — overlay(bytea PLACING bytea
            // FROM n [FOR len]) splices at the byte level.
            if let (Value::Bytes(sb), Value::Bytes(rb)) = (&args[0], &args[1]) {
                let int_of = |v: &Value<'_>| -> Option<i64> {
                    match v {
                        Value::Int(n) => Some(i64::from(*n)),
                        Value::BigInt(n) => Some(*n),
                        Value::SmallInt(n) => Some(i64::from(*n)),
                        _ => None,
                    }
                };
                let Some(start) = int_of(&args[2]) else {
                    return Err(EvalError::TypeMismatch {
                        detail: "overlay(): start must be integer".into(),
                    });
                };
                let for_len = match args.get(3) {
                    None => rb.len() as i64,
                    Some(v) => int_of(v).ok_or_else(|| EvalError::TypeMismatch {
                        detail: "overlay(): length must be integer".into(),
                    })?,
                };
                let s0 = ((start - 1).max(0) as usize).min(sb.len());
                let after = (s0 + for_len.max(0) as usize).min(sb.len());
                let mut out: alloc::vec::Vec<u8> = alloc::vec::Vec::new();
                out.extend_from_slice(&sb[..s0]);
                out.extend_from_slice(rb);
                out.extend_from_slice(&sb[after..]);
                return Ok(Value::Bytes(out.into()));
            }
            let s = match &args[0] {
                Value::Text(s) => s.as_ref(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "overlay(): source must be text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let placing = match &args[1] {
                Value::Text(s) => s.as_ref(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "overlay(): replacement must be text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let start = match &args[2] {
                Value::Int(n) => *n as i64,
                Value::BigInt(n) => *n,
                Value::SmallInt(n) => i64::from(*n),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "overlay(): start must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if start < 1 {
                return Err(EvalError::TypeMismatch {
                    detail: "overlay(): start must be >= 1".into(),
                });
            }
            let placing_char_count = placing.chars().count();
            let length = if args.len() == 4 {
                match &args[3] {
                    Value::Int(n) => *n as i64,
                    Value::BigInt(n) => *n,
                    Value::SmallInt(n) => i64::from(*n),
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "overlay(): length must be integer, got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                }
            } else {
                placing_char_count as i64
            };
            let start_idx = (start - 1) as usize;
            let end_idx = start_idx.saturating_add(length.max(0) as usize);
            let mut out = alloc::string::String::new();
            for (i, ch) in s.chars().enumerate() {
                if i < start_idx {
                    out.push(ch);
                } else if i == start_idx {
                    out.push_str(placing);
                }
                if i >= end_idx {
                    out.push(ch);
                }
            }
            // Handle start_idx at end of source.
            if start_idx >= s.chars().count() {
                out.push_str(placing);
            }
            Ok(Value::text(out))
        }
        // v7.37.17 (17.6 siblings) — set_bit / get_bit / set_byte /
        // get_byte for bytea manipulation. PG-standard low-level
        // byte / bit access.
        "get_byte" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("get_byte"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let b = match &args[0] {
                Value::Bytes(b) => b,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "get_byte(): needs bytea, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let idx = match &args[1] {
                Value::Int(n) => *n as i64,
                Value::BigInt(n) => *n,
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "get_byte(): index must be integer".into(),
                    });
                }
            };
            if idx < 0 || (idx as usize) >= b.len() {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "index {idx} out of valid range, 0..{}",
                        b.len().saturating_sub(1)
                    ),
                });
            }
            Ok(Value::Int(i32::from(b[idx as usize])))
        }
        "get_bit" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("get_bit"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            // PG `get_bit(bit/varbit, n)`: bit strings are MSB-first with bit 0
            // the leftmost bit, and the range is the bit length (not bytes*8).
            if let Value::BitString { nbits, bytes } = &args[0] {
                let bit_idx = match &args[1] {
                    Value::Int(n) => i64::from(*n),
                    Value::BigInt(n) => *n,
                    _ => {
                        return Err(EvalError::TypeMismatch {
                            detail: "get_bit(): index must be integer".into(),
                        });
                    }
                };
                if bit_idx < 0 || (bit_idx as u64) >= u64::from(*nbits) {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "index {bit_idx} out of valid range, 0..{}",
                            nbits.saturating_sub(1)
                        ),
                    });
                }
                let byte_idx = (bit_idx as usize) / 8;
                let bit_off = (bit_idx as usize) % 8;
                let bit = (bytes[byte_idx] >> (7 - bit_off)) & 1;
                return Ok(Value::Int(i32::from(bit)));
            }
            let b = match &args[0] {
                Value::Bytes(b) => b,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "get_bit(): needs bytea, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let bit_idx = match &args[1] {
                Value::Int(n) => *n as i64,
                Value::BigInt(n) => *n,
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "get_bit(): index must be integer".into(),
                    });
                }
            };
            if bit_idx < 0 || (bit_idx as usize) >= b.len() * 8 {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "index {bit_idx} out of valid range, 0..{}",
                        (b.len() * 8).saturating_sub(1)
                    ),
                });
            }
            let byte_idx = (bit_idx as usize) / 8;
            let bit_off = (bit_idx as usize) % 8;
            let bit = (b[byte_idx] >> bit_off) & 1;
            Ok(Value::Int(i32::from(bit)))
        }
        // v7.37.17 (17.6 siblings) — set_byte(bytea, index, val) /
        // set_bit(bytea, bit_index, val). Complements get_byte /
        // get_bit; returns modified bytea copy.
        "set_byte" => {
            if args.len() != 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("set_byte"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let b = match &args[0] {
                Value::Bytes(b) => b.as_ref(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "set_byte(): needs bytea, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let idx = match &args[1] {
                Value::Int(n) => *n as i64,
                Value::BigInt(n) => *n,
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "set_byte(): index must be integer".into(),
                    });
                }
            };
            let val = match &args[2] {
                Value::Int(n) => *n as i64,
                Value::BigInt(n) => *n,
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "set_byte(): value must be integer".into(),
                    });
                }
            };
            if idx < 0 || (idx as usize) >= b.len() {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "index {idx} out of valid range, 0..{}",
                        b.len().saturating_sub(1)
                    ),
                });
            }
            if !(0..=255).contains(&val) {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("set_byte(): value {val} not in 0..=255"),
                });
            }
            let mut out = b.to_vec();
            out[idx as usize] = val as u8;
            Ok(Value::Bytes(out.into()))
        }
        "set_bit" => {
            if args.len() != 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("set_bit"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            // PG `set_bit(bit/varbit, n, v)`: MSB-first, range is the bit
            // length; returns the modified bit string (not a bytea).
            if let Value::BitString { nbits, bytes } = &args[0] {
                let bit_idx = match &args[1] {
                    Value::Int(n) => i64::from(*n),
                    Value::BigInt(n) => *n,
                    _ => {
                        return Err(EvalError::TypeMismatch {
                            detail: "set_bit(): index must be integer".into(),
                        });
                    }
                };
                let val = match &args[2] {
                    Value::Int(n) => i64::from(*n),
                    Value::BigInt(n) => *n,
                    _ => {
                        return Err(EvalError::TypeMismatch {
                            detail: "set_bit(): value must be integer".into(),
                        });
                    }
                };
                if bit_idx < 0 || (bit_idx as u64) >= u64::from(*nbits) {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "index {bit_idx} out of valid range, 0..{}",
                            nbits.saturating_sub(1)
                        ),
                    });
                }
                if val != 0 && val != 1 {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!("set_bit(): value {val} must be 0 or 1"),
                    });
                }
                let mut out = bytes.to_vec();
                let byte_idx = (bit_idx as usize) / 8;
                let bit_off = (bit_idx as usize) % 8;
                let mask = 1u8 << (7 - bit_off);
                if val == 1 {
                    out[byte_idx] |= mask;
                } else {
                    out[byte_idx] &= !mask;
                }
                return Ok(Value::BitString { nbits: *nbits, bytes: out.into() });
            }
            let b = match &args[0] {
                Value::Bytes(b) => b.as_ref(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "set_bit(): needs bytea, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let bit_idx = match &args[1] {
                Value::Int(n) => *n as i64,
                Value::BigInt(n) => *n,
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "set_bit(): index must be integer".into(),
                    });
                }
            };
            let val = match &args[2] {
                Value::Int(n) => *n as i64,
                Value::BigInt(n) => *n,
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "set_bit(): value must be integer".into(),
                    });
                }
            };
            if bit_idx < 0 || (bit_idx as usize) >= b.len() * 8 {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "index {bit_idx} out of valid range, 0..{}",
                        (b.len() * 8).saturating_sub(1)
                    ),
                });
            }
            if val != 0 && val != 1 {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("set_bit(): value {val} must be 0 or 1"),
                });
            }
            let mut out = b.to_vec();
            let byte_idx = (bit_idx as usize) / 8;
            let bit_off = (bit_idx as usize) % 8;
            let mask = 1u8 << bit_off;
            if val == 1 {
                out[byte_idx] |= mask;
            } else {
                out[byte_idx] &= !mask;
            }
            Ok(Value::Bytes(out.into()))
        }
        // v7.37.17 (17.6 siblings) — index-property probes that
        // psql \d output + monitoring exporters emit.
        //
        //   pg_index_has_property(indexoid, name)       → bool
        //   pg_indexam_has_property(amoid, name)        → bool
        //   pg_index_column_has_property(indexoid, col, name) → bool
        //
        // SPG's BTree AM supports all standard properties (ordered
        // + scan / bitmapscan / search); custom AMs (Hash/GiST etc.)
        // land with v7.39 indexes epic. Returning true here matches
        // BTree's PG behavior for the common property queries
        // ("returnable", "orderable", "search_array", etc.).
        "pg_index_has_property"
        | "pg_indexam_has_property"
        | "pg_index_column_has_property" => Ok(Value::Bool(true)),
        // v7.37.17 (17.6 siblings) — schema-visibility probes. SPG uses a
        // single `public` namespace, so anything the caller can reference is
        // visible. psql \d + ORMs check these.
        //
        // v7.39 (round 518) — but "anything the caller can reference" is the
        // point, and these answered TRUE for an oid that references NOTHING.
        // PG answers NULL there — it looks the object up first — so a tool
        // asking about a dropped relation was told it was visible. Found by
        // the constant-answer sweep: `pg_table_is_visible('pg_class')` and
        // `pg_table_is_visible(999999)` gave the same answer where PG's
        // differ.
        "pg_type_is_visible"
        | "pg_table_is_visible"
        | "pg_function_is_visible"
        | "pg_operator_is_visible"
        | "pg_opclass_is_visible"
        | "pg_ts_config_is_visible"
        | "pg_ts_dict_is_visible"
        | "pg_ts_parser_is_visible"
        | "pg_ts_template_is_visible" => match args.first() {
            Some(Value::Null) | None => Ok(Value::Null),
            Some(v) => {
                let oid = match v {
                    Value::Int(n) => i64::from(*n),
                    Value::BigInt(n) => *n,
                    // A regclass / regproc VALUE only exists because the
                    // cast that made it resolved the name, so the object is
                    // there whether or not this engine's oid tables know the
                    // number — which is what made a first cut answer NULL for
                    // `pg_table_is_visible('pg_class'::regclass)`. Same for a
                    // resolved name rendered as text (regconfig et al.).
                    _ => return Ok(Value::Bool(true)),
                };
                Ok(if oid_names_something(oid, ctx) {
                    Value::Bool(true)
                } else {
                    Value::Null
                })
            }
        },
        // pg_get_serial_sequence is already handled above; keep
        // this location as the anchor for the visibility family.
        //
        // pg_relation_is_publishable / pg_get_publication_tables —
        // logical-decoding auxiliary probes. Return true / NULL
        // (SPG's publication surface handles the real lookup;
        // these are the wire-protocol-agnostic scalar aliases).
        "pg_relation_is_publishable" => Ok(Value::Bool(true)),
        "pg_get_publication_tables" => Ok(Value::Null),
        // pg_stat_get_activity(pid) — returns a row from the
        // activity view. Return NULL for the scalar surface;
        // real callers use the pg_stat_activity view.
        "pg_stat_get_activity" | "pg_stat_get_backend_activity" => Ok(Value::Null),
        // v7.37.17 (17.6 siblings) — pg_stat_get_bgwriter_* +
        // pg_stat_get_wal_* + pg_stat_get_archiver families.
        // Aggregate cluster-wide counter probes emitted by
        // postgres_exporter's default scrape.
        "pg_stat_get_bgwriter_timed_checkpoints"
        | "pg_stat_get_bgwriter_requested_checkpoints"
        | "pg_stat_get_bgwriter_buf_written_checkpoints"
        | "pg_stat_get_bgwriter_buf_written_clean"
        | "pg_stat_get_bgwriter_maxwritten_clean"
        | "pg_stat_get_buf_written_backend"
        | "pg_stat_get_buf_fsync_backend"
        | "pg_stat_get_buf_alloc"
        | "pg_stat_get_checkpoint_write_time"
        | "pg_stat_get_checkpoint_sync_time"
        | "pg_stat_get_wal_records"
        | "pg_stat_get_wal_fpi"
        | "pg_stat_get_wal_bytes"
        | "pg_stat_get_wal_buffers_full"
        | "pg_stat_get_wal_write"
        | "pg_stat_get_wal_sync"
        | "pg_stat_get_wal_write_time"
        | "pg_stat_get_wal_sync_time"
        | "pg_stat_get_archiver_archived_count"
        | "pg_stat_get_archiver_failed_count"
        | "pg_stat_get_analyze_count"
        | "pg_stat_get_autoanalyze_count"
        | "pg_stat_get_vacuum_count"
        | "pg_stat_get_autovacuum_count"
        | "pg_stat_get_live_tuples"
        | "pg_stat_get_dead_tuples"
        | "pg_stat_get_mod_since_analyze"
        | "pg_stat_get_ins_since_vacuum"
        | "pg_stat_get_tuples_inserted"
        | "pg_stat_get_tuples_updated"
        | "pg_stat_get_tuples_deleted"
        | "pg_stat_get_tuples_hot_updated"
        | "pg_stat_get_tuples_newpage_updated"
        | "pg_stat_get_numscans"
        | "pg_stat_get_tuples_returned"
        | "pg_stat_get_tuples_fetched"
        | "pg_stat_get_blocks_fetched"
        | "pg_stat_get_blocks_hit"
        | "pg_stat_get_xact_tuples_inserted"
        | "pg_stat_get_xact_tuples_updated"
        | "pg_stat_get_xact_tuples_deleted"
        | "pg_stat_get_xact_tuples_hot_updated"
        | "pg_stat_get_xact_tuples_newpage_updated"
        | "pg_stat_get_xact_numscans"
        | "pg_stat_get_xact_tuples_returned"
        | "pg_stat_get_xact_tuples_fetched"
        | "pg_stat_get_xact_blocks_fetched"
        | "pg_stat_get_xact_blocks_hit" => Ok(Value::BigInt(0)),
        // Timestamp-shaped ones.
        "pg_stat_get_bgwriter_stat_reset_time"
        | "pg_stat_get_archiver_last_archived_time"
        | "pg_stat_get_archiver_last_failed_time"
        | "pg_stat_get_archiver_stat_reset_time"
        | "pg_stat_get_last_analyze_time"
        | "pg_stat_get_last_autoanalyze_time"
        | "pg_stat_get_last_vacuum_time"
        | "pg_stat_get_last_autovacuum_time" => Ok(Value::Null),
        // Text-shaped ones.
        "pg_stat_get_archiver_last_archived_wal"
        | "pg_stat_get_archiver_last_failed_wal" => {
            Ok(Value::text::<String>(String::new()))
        }
        // v7.37.17 (17.6 siblings) — pg_stat_get_db_* family.
        // Per-database counter probes; postgres_exporter emits
        // these in the "high cardinality" scrape mode. Return
        // 0 (or NULL for timestamp-shaped ones) so scrapes
        // succeed with zero-baseline metrics.
        "pg_stat_get_db_xact_commit"
        | "pg_stat_get_db_xact_rollback"
        | "pg_stat_get_db_blocks_fetched"
        | "pg_stat_get_db_blocks_hit"
        | "pg_stat_get_db_tuples_returned"
        | "pg_stat_get_db_tuples_fetched"
        | "pg_stat_get_db_tuples_inserted"
        | "pg_stat_get_db_tuples_updated"
        | "pg_stat_get_db_tuples_deleted"
        | "pg_stat_get_db_conflict_all"
        | "pg_stat_get_db_conflict_tablespace"
        | "pg_stat_get_db_conflict_lock"
        | "pg_stat_get_db_conflict_snapshot"
        | "pg_stat_get_db_conflict_bufferpin"
        | "pg_stat_get_db_conflict_startup_deadlock"
        | "pg_stat_get_db_conflict_logicalslot"
        | "pg_stat_get_db_deadlocks"
        | "pg_stat_get_db_checksum_failures"
        | "pg_stat_get_db_active_time"
        | "pg_stat_get_db_idle_in_transaction_time"
        | "pg_stat_get_db_session_time"
        | "pg_stat_get_db_sessions"
        | "pg_stat_get_db_sessions_abandoned"
        | "pg_stat_get_db_sessions_fatal"
        | "pg_stat_get_db_sessions_killed"
        | "pg_stat_get_db_temp_bytes"
        | "pg_stat_get_db_temp_files"
        | "pg_stat_get_db_numbackends"
        | "pg_stat_get_db_blk_read_time"
        | "pg_stat_get_db_blk_write_time" => Ok(Value::BigInt(0)),
        // Timestamp-shaped db-stat probes.
        "pg_stat_get_db_stat_reset_time"
        | "pg_stat_get_db_checksum_last_failure" => Ok(Value::Null),
        // v7.37.17 (17.6 siblings) — pg_stat_get_snapshot_timestamp
        // returns the timestamp when the stats snapshot was taken.
        // Monitoring dashboards + postgres_exporter check this to
        // detect frozen stats. Return the 2020-01-01 anchor
        // consistent with pg_backend_start_time; v7.38 wall-clock
        // plumbing replaces this with a real per-scrape timestamp.
        "pg_stat_get_snapshot_timestamp" | "pg_stat_get_stat_snapshot_timestamp" => {
            const ANCHOR_2020_UTC: i64 = 1_577_836_800_000_000;
            Ok(Value::Timestamp(ANCHOR_2020_UTC))
        }
        // v7.37.17 (17.6 siblings) — array_to_json(arr [, pretty])
        // returns JSON text representation of an array. `pretty`
        // when true adds newlines between elements. Multi-dim arrays
        // queue with v7.40 array-model widening.
        "array_to_json" => {
            if args.is_empty() || args.len() > 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("array_to_json"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) {
                return Ok(Value::Null);
            }
            let pretty = matches!(args.get(1), Some(Value::Bool(true)));
            // v7.39 (round 521) — PG's pretty form opens on the SAME line
            // as the first element and closes on the last: `[1,\n 2,\n 3]`.
            // This wrote `[\n 1,\n 2,\n 3\n]`, which is a reasonable
            // shape and not PG's.
            let sep = if pretty { ",\n " } else { "," };
            let opener = "[";
            let closer = "]";
            let mut out = alloc::string::String::from(opener);
            // v7.39 (read01 round 76) — one shared element menu: this used
            // to carry its own text/int/bigint-only match, so a bool[] or a
            // 2-D matrix was rejected with "needs array, got IntArray2D" —
            // an error that accuses the caller of passing a non-array while
            // naming an array type.
            let Some(elems) = crate::eval::values::array_elements(&args[0]) else {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "array_to_json(): needs array, got {}",
                        crate::conversions::pg_type_name_for_error_opt(args[0].data_type())
                    ),
                });
            };
            let items: alloc::vec::Vec<alloc::string::String> = elems
                .iter()
                .map(crate::json::value_to_json_text)
                .collect();
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(sep);
                }
                out.push_str(item);
            }
            out.push_str(closer);
            Ok(Value::json(out))
        }
        // v7.37.17 (17.6 siblings) — Interval canonicalizers.
        // PG's `justify_days`, `justify_hours`, `justify_interval`
        // normalize an interval's {months, days, micros} tuple:
        //
        //   justify_days(interval)     : days ≥ 30 → months += days/30
        //   justify_hours(interval)    : micros ≥ 24h → days += micros/24h
        //   justify_interval(interval) : both, iteratively
        //
        // Only the +wrap direction; negative slots stay signed in PG,
        // so we mirror that. NULL passthrough.
        "justify_days" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("justify_days"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.38.19 — an infinity is already justified, and the
                // fields it carries are the extremes, so the arithmetic
                // below would overflow on a value PostgreSQL hands back
                // unchanged.
                Value::Interval { kind, .. } if !kind.is_finite() => Ok(Value::Interval {
                    months: 0,
                    days: 0,
                    micros: 0,
                    kind: *kind,
                }),
                Value::Interval { months, days, micros, kind } => {
                    let extra_months: i32 = days.div_euclid(30);
                    let leftover_days: i32 = days.rem_euclid(30);
                    Ok(Value::Interval {
                        months: months + extra_months,
                        days: leftover_days,
                        micros: *micros,
                        kind: *kind,
                    })
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        // v7.39 (round 621) — PG's type name, not a Rust
                        // Debug of an internal enum: this said `got Some(Text)`.
                        "justify_days() needs interval, got {}",
                        other.data_type().map_or_else(
                            || alloc::string::String::from("unknown"),
                            crate::conversions::pg_type_name_for_error,
                        )
                    ),
                }),
            }
        }
        "justify_hours" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("justify_hours"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.38.19 — an infinity is already justified, and the
                // fields it carries are the extremes, so the arithmetic
                // below would overflow on a value PostgreSQL hands back
                // unchanged.
                Value::Interval { kind, .. } if !kind.is_finite() => Ok(Value::Interval {
                    months: 0,
                    days: 0,
                    micros: 0,
                    kind: *kind,
                }),
                Value::Interval { months, days, micros, kind } => {
                    const DAY_US: i64 = 24 * 60 * 60 * 1_000_000;
                    let extra_days_i64 = micros.div_euclid(DAY_US);
                    let leftover_micros = micros.rem_euclid(DAY_US);
                    let extra_days: i32 =
                        i32::try_from(extra_days_i64).unwrap_or(i32::MAX);
                    Ok(Value::Interval {
                        months: *months,
                        days: days + extra_days,
                        micros: leftover_micros,
                        kind: *kind,
                    })
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        // v7.39 (round 621) — PG's type name, not a Rust
                        // Debug of an internal enum: this said `got Some(Text)`.
                        "justify_hours() needs interval, got {}",
                        other.data_type().map_or_else(
                            || alloc::string::String::from("unknown"),
                            crate::conversions::pg_type_name_for_error,
                        )
                    ),
                }),
            }
        }
        "justify_interval" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("justify_interval"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.38.19 — an infinity is already justified, and the
                // fields it carries are the extremes, so the arithmetic
                // below would overflow on a value PostgreSQL hands back
                // unchanged.
                Value::Interval { kind, .. } if !kind.is_finite() => Ok(Value::Interval {
                    months: 0,
                    days: 0,
                    micros: 0,
                    kind: *kind,
                }),
                Value::Interval { months, days, micros, kind } => {
                    const DAY_US: i64 = 24 * 60 * 60 * 1_000_000;
                    let extra_days_i64 = micros.div_euclid(DAY_US);
                    let leftover_micros = micros.rem_euclid(DAY_US);
                    let extra_days: i32 =
                        i32::try_from(extra_days_i64).unwrap_or(i32::MAX);
                    let total_days = days + extra_days;
                    let extra_months: i32 = total_days.div_euclid(30);
                    let leftover_days: i32 = total_days.rem_euclid(30);
                    Ok(Value::Interval {
                        months: months + extra_months,
                        days: leftover_days,
                        micros: leftover_micros,
                        kind: *kind,
                    })
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        // v7.39 (round 621) — PG's type name, not a Rust
                        // Debug of an internal enum: this said `got Some(Text)`.
                        "justify_interval() needs interval, got {}",
                        other.data_type().map_or_else(
                            || alloc::string::String::from("unknown"),
                            crate::conversions::pg_type_name_for_error,
                        )
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — snapshot export / import
        // family. SPG doesn't yet ship a snapshot text serializer
        // (queues with v7.38 MVCC Phase C); return NULL / true so
        // callers can defensively probe.
        "pg_export_snapshot" | "pg_snapshot" => Ok(Value::Null),
        // pg_import_snapshot / pg_import_serialized_snapshot don't
        // return anything meaningful in scalar form.
        "pg_import_snapshot" | "pg_import_serialized_snapshot" => Ok(Value::Null),
        // v7.39 (round 517) — `pg_visible_in_snapshot` used to answer TRUE
        // for everything, with a comment reading "no MVCC-yet model". SPG
        // has had MVCC since v7.37.15, and the stub outlived it: a caller
        // probing a snapshot got "visible" for an id the snapshot excludes.
        // It shares the real check with `txid_visible_in_snapshot` below —
        // same function, PG just gives the two different argument types.
        // pg_last_xid — returns the last committed xid. Similar
        // shape to txid_current; use next_tx_id.
        "pg_last_xid" => Ok(Value::BigInt(0)),
        // v7.37.17 (17.6 siblings) — WAL utility probes. SPG uses
        // seq_no not PG-style LSN; return NULL until seq_no ↔ LSN
        // mapping ships with the replication-protocol RFC.
        //
        //   pg_walfile_name(lsn)         → NULL
        //   pg_walfile_name_offset(lsn)  → NULL
        //   pg_split_walfile_name(name)  → NULL
        //   pg_ls_slru()                 → NULL
        //   pg_ls_replslotdir()          → NULL
        //   pg_promote(...)              → true (accept-and-no-op —
        //                                    SPG is single-writer)
        //   pg_reload_conf()             → true (SPG config is
        //                                       CLI/env-only, no
        //                                       reload semantics)
        //   pg_rotate_logfile()          → true (no-op)
        //   pg_rotate_logfile_v2()       → true
        //   pg_switch_wal()              → NULL (returns LSN of
        //                                       switched location)
        "pg_walfile_name"
        | "pg_walfile_name_offset"
        | "pg_split_walfile_name"
        | "pg_ls_slru"
        | "pg_ls_replslotdir"
        | "pg_switch_wal"
        | "pg_control_system"
        | "pg_control_recovery"
        | "pg_control_checkpoint"
        | "pg_control_init" => Ok(Value::Null),
        "pg_promote" | "pg_reload_conf" | "pg_rotate_logfile" | "pg_rotate_logfile_v2" => {
            Ok(Value::Bool(true))
        }
        // v7.37.17 (17.6 siblings) — logging / config-file probes.
        // psql \d + tools query these. SPG uses stderr for logs and
        // env/CLI for config, so return NULL / empty text.
        "pg_current_logfile" => Ok(Value::text::<String>(String::new())),
        "pg_hba_file_rules" | "pg_ident_file_mappings" | "pg_config" => {
            Ok(Value::Null)
        }
        // SRF settings/metadata readers — psql tab-completion
        // (pg_get_keywords), reloptions expansion
        // (pg_options_to_table), timezone catalogs, partition-tree
        // walker, extended-stats reader, logical-decoding dirs.
        // Scalar surface: NULL keeps the callers parseable.
        "pg_get_keywords"
        | "pg_options_to_table"
        | "pg_show_all_settings"
        | "pg_show_all_file_settings"
        | "pg_timezone_names"
        | "pg_timezone_abbrevs"
        | "pg_partition_tree"
        | "pg_mcv_list_items"
        | "pg_ls_logicalmapdir"
        | "pg_ls_logicalsnapdir" => Ok(Value::Null),
        // Replication-origin family — pg_recvlogical / pglogical
        // probe. SPG has no logical replication yet.
        // v8.0 — the six PG types `void` are split out below. They were
        // in this arm, which comes FIRST and therefore won: the new arm
        // was unreachable and `pg_typeof(pg_replication_origin_xact_reset())`
        // still answered `unknown`. Caught by running the whole family
        // against PG rather than the one function that started it.
        "pg_replication_origin_create"
        | "pg_replication_origin_oid"
        | "pg_replication_origin_progress"
        | "pg_replication_origin_session_is_setup"
        | "pg_replication_origin_session_progress"
        | "pg_show_replication_origin_status" => Ok(Value::Null),
        // v8.0 — the void-returning members of the same family. PG types
        // `advance` / `drop` / the four session+xact ones `void`; the
        // rest of the arm above returns a value or NULL and stays.
        "pg_replication_origin_advance"
        | "pg_replication_origin_drop"
        | "pg_replication_origin_session_reset"
        | "pg_replication_origin_session_setup"
        | "pg_replication_origin_xact_reset"
        | "pg_replication_origin_xact_setup" => Ok(Value::Void),
        // v7.39 (round 550) — replication-slot admin, for real.
        //
        // The whole family answered NULL, with a note saying a
        // scalar-surface NULL was fine. It was not: a setup script ran
        // clean and created nothing, and
        // `pg_drop_replication_slot('nosuchslot')` reported success
        // where PG raises. The two that MAKE and UNMAKE a slot are
        // handled by the caller against the catalog (they need &mut);
        // reaching here means a read-only context, which is an error
        // rather than a quiet NULL.
        "pg_copy_physical_replication_slot"
        | "pg_copy_logical_replication_slot"
        | "pg_replication_slot_advance" => Err(EvalError::TypeMismatch {
            detail: alloc::format!("{name}() is not supported"),
        }),
        // Logical-decoding consumers — SETOF change streams +
        // message emission. SPG's replication protocol RFC
        // (MAGIC_SUB/MAGIC_REPL) owns the real semantics; NULL
        // keeps wal2json/debezium-style probe queries parseable.
        "pg_logical_slot_get_changes"
        | "pg_logical_slot_peek_changes"
        | "pg_logical_slot_get_binary_changes"
        | "pg_logical_slot_peek_binary_changes" => Ok(Value::Null),
        // pg_logical_emit_message(transactional, prefix, content) —
        // writes a message WAL record, returns its LSN. SPG's WAL
        // has no message record type; return the same '0/0' text
        // LSN as the pg_current_wal_lsn family.
        "pg_logical_emit_message" => {
            Ok(Value::text::<String>("0/0".into()))
        }
        // Collation versioning — SPG collates via Rust's Unicode
        // tables, so the actual version is the Unicode version we
        // ship (aligned with unicode_version() at 15.0). Never
        // reports a mismatch warning because there is exactly one
        // collation provider.
        "pg_collation_actual_version"
        | "pg_database_collation_actual_version" => {
            match args.first() {
                Some(Value::Null) => Ok(Value::Null),
                _ => Ok(Value::text::<String>("15.0".into())),
            }
        }
        // pg_import_system_collations(schema) — count of collations
        // imported from the OS. SPG has a single builtin provider;
        // nothing to import → 0.
        "pg_import_system_collations" => Ok(Value::Int(0)),
        // Trigger-function names that appear in CREATE TRIGGER
        // statements from pg_dump. Calling them directly as scalars
        // (some ORMs probe existence this way) returns NULL.
        // v7.39 (round 637) — PG REFUSES these when they are called as a
        // scalar, and says which manager should have called them. The NULL
        // here was for ORM existence probes, but an ORM probing PG gets the
        // error, so the error is what matching PG means. Messages measured:
        //
        //   tsvector_update_trigger: not fired by trigger manager
        //   suppress_redundant_updates_trigger: must be called as trigger
        //
        // (`tsvector_update_trigger_column` reports under the first name in
        // PG too, which is why both spell it the same way.)
        "tsvector_update_trigger" | "tsvector_update_trigger_column" => {
            Err(EvalError::TypeMismatch {
                detail: "tsvector_update_trigger: not fired by trigger manager".into(),
            })
        }
        "suppress_redundant_updates_trigger" => Err(EvalError::TypeMismatch {
            detail: "suppress_redundant_updates_trigger: must be called as trigger".into(),
        }),
        // pg_nextoid(rel, col, index) — binary-upgrade-only oid
        // allocator; binary_upgrade_* setters are pg_upgrade
        // internals. NULL keeps pg_upgrade-generated dumps moving.
        // v8.0 — `pg_nextoid` is NOT in this group's return type: PG
        // types it `oid`, the ten setters below `void`. They were one
        // arm answering NULL for both.
        "pg_nextoid" => Ok(Value::Null),
        "binary_upgrade_set_next_pg_type_oid"
        | "binary_upgrade_set_next_array_pg_type_oid"
        | "binary_upgrade_set_next_heap_pg_class_oid"
        | "binary_upgrade_set_next_index_pg_class_oid"
        | "binary_upgrade_set_next_toast_pg_class_oid"
        | "binary_upgrade_set_next_pg_enum_oid"
        | "binary_upgrade_set_next_pg_authid_oid"
        | "binary_upgrade_set_record_init_privs"
        | "binary_upgrade_set_missing_value"
        | "binary_upgrade_create_empty_extension" => Ok(Value::Void),
        // v7.37.17 (17.6 siblings) — pg_stat_reset* family. Returns
        // void (NULL) — monitoring / admin dashboards call these on
        // schedule to reset counters. SPG's counters are session-
        // scoped and reset on Engine::new() today; a real reset arm
        // that clears query_stats + storage counters queues with
        // v7.38 observability epic.
        "pg_stat_reset"
        | "pg_stat_reset_shared"
        | "pg_stat_reset_single_table_counters"
        | "pg_stat_reset_single_function_counters"
        | "pg_stat_reset_slru"
        | "pg_stat_reset_replication_slot"
        | "pg_stat_reset_subscription_stats" => Ok(Value::Void),
        // pg_stat_clear_snapshot — clear the per-session stats
        // snapshot. Same treatment: return void.
        "pg_stat_clear_snapshot" => Ok(Value::Void),
        // pg_stat_force_next_flush — force next stats flush to
        // shared memory. SPG's stats are synchronous; no-op.
        "pg_stat_force_next_flush" => Ok(Value::Void),
        // v7.37.17 (17.6 siblings) — transaction ID probes. SPG
        // uses u64 tx IDs that never wrap; these return the current
        // tx ID as BigInt. txid_ names are pre-PG 13 aliases for
        // the pg_ names.
        // v7.38 (T24) — SPG's writer versions ARE its transaction ids, so these
        // report the real id. A transaction's id is allocated at BEGIN, hence
        // stable across its statements (as in PG); in autocommit an id exists
        // only once the statement has written.
        "txid_current" | "pg_current_xact_id" => {
            let id = current_or_assign_xid(ctx);
            Ok(Value::BigInt(i64::try_from(id).unwrap_or(i64::MAX)))
        }
        // NULL until this transaction has been assigned an id, as in PG.
        "txid_current_if_assigned" | "pg_current_xact_id_if_assigned" => Ok(ctx
            .xact
            .and_then(|x| x.current)
            .or_else(|| ctx.assigned_xid.get())
            .map_or(Value::Null, |v| {
                Value::BigInt(i64::try_from(v).unwrap_or(i64::MAX))
            })),
        // txid_current_snapshot / pg_current_snapshot — full snapshot
        // structure with xmin/xmax/xip_list. Return NULL for the
        // scalar surface until we have a snapshot text type.
        // v7.39 (round 518) — `txid_current_snapshot()` answered NULL, so a
        // caller could not read the snapshot it was about to be compared
        // against. The engine has one; this renders it in PG's
        // `xmin:xmax:xip_list` form, which is exactly what
        // `txid_visible_in_snapshot` (round 517) reads back.
        "txid_current_snapshot" | "pg_current_snapshot" if args.is_empty() => {
            let Some(engine) = ctx.engine else {
                return Ok(Value::Null);
            };
            let snap = engine.current_snapshot();
            let xip = snap.in_progress.ids();
            let xmin = xip.first().copied().unwrap_or(snap.version);
            Ok(Value::text(alloc::format!(
                "{xmin}:{}:{}",
                snap.version,
                xip.iter()
                    .map(alloc::string::ToString::to_string)
                    .collect::<alloc::vec::Vec<_>>()
                    .join(",")
            )))
        }
        "txid_current_snapshot"
        | "pg_current_snapshot"
        | "pg_snapshot_xmin"
        | "pg_snapshot_xmax"
        | "pg_snapshot_xip"
        | "txid_snapshot_xmin"
        | "txid_snapshot_xmax"
        | "txid_snapshot_xip" => Ok(Value::Null),
        // v7.38 (T24 / U22) — txid_status / pg_xact_status report the real
        // three-state answer off the engine's version sets. Previously this
        // always said "committed", which is wrong for an in-flight or
        // rolled-back transaction. An id above the allocation cursor was never
        // handed out; PG errors on it rather than guessing.
        "txid_status" | "pg_xact_status" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let id = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Int(n) => i64::from(*n),
                Value::BigInt(n) => *n,
                Value::SmallInt(n) => i64::from(*n),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "{name}(): argument must be a transaction id, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let Ok(v) = u64::try_from(id) else {
                return Err(EvalError::TypeMismatch {
                    detail: format!("transaction ID {id} is in the future"),
                });
            };
            if v >= spg_storage::row_header::current_version() {
                return Err(EvalError::TypeMismatch {
                    detail: format!("transaction ID {v} is in the future"),
                });
            }
            // The caller's own transaction is in flight by definition — this is
            // what `txid_status(txid_current())` probes.
            let is_own = ctx.xact.and_then(|x| x.current) == Some(v)
                || ctx.assigned_xid.get() == Some(v);
            let status = if is_own {
                "in progress"
            } else {
                match ctx.xact.map(|x| x.status(v)) {
                    Some(spg_storage::snapshot::XactStatus::InProgress) => "in progress",
                    Some(spg_storage::snapshot::XactStatus::Aborted) => "aborted",
                    _ => "committed",
                }
            };
            Ok(Value::text::<String>(status.into()))
        }
        // pg_notification_queue_usage — % of notification queue in
        // use. Return 0.0 (SPG has no notification queue yet).
        "pg_notification_queue_usage" => Ok(Value::Float(0.0)),
        // v7.37.17 (17.6 siblings) — jsonb_object_keys returns the
        // top-level keys of a jsonb object. v7.39 (round 771 audit) —
        // the FROM/SRF surface answers one row per key exactly as PG
        // does now (measured; the old note described a scalar
        // TextArray simplification). This scalar arm remains the
        // projection-position building block. Errors on non-object
        // input (matches PG).
        "jsonb_object_keys" | "json_object_keys" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // Text accepted alongside Json so the FROM-position
                // SRF rewrite (string literal argument, no jsonb cast
                // context) reaches this arm.
                Value::Json(s) | Value::Text(s) => {
                    let parsed =
                        crate::json::parse(s).map_err(|e| EvalError::TypeMismatch {
                            detail: format!("{name}(): JSON parse failed: {e}"),
                        })?;
                    match parsed {
                        crate::json::JsonValue::Object(members) => {
                            let mut keys: alloc::vec::Vec<alloc::string::String> =
                                members.into_iter().map(|(k, _)| k).collect();
                            // v7.39 (read01 jsonb) — jsonb_object_keys returns
                            // keys in the canonical stored order (length, then
                            // bytes); json_object_keys keeps insertion order.
                            if name == "jsonb_object_keys" {
                                keys.sort_by(|a, b| {
                                    a.len().cmp(&b.len()).then_with(|| a.as_bytes().cmp(b.as_bytes()))
                                });
                            }
                            Ok(Value::TextArray(keys.into_iter().map(Some).collect()))
                        }
                        // v7.39 (read01 jsonfuncs.c) — PG splits the
                        // wording by the actual type (22023).
                        crate::json::JsonValue::Array(_) => Err(EvalError::TypeMismatch {
                            detail: format!("cannot call {name} on an array"),
                        }),
                        _ => Err(EvalError::TypeMismatch {
                            detail: format!("cannot call {name} on a scalar"),
                        }),
                    }
                }
                other => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "{name}() needs jsonb, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — jsonb_strip_nulls(jsonb)
        // removes null-valued keys from object members (recurses
        // into nested objects + arrays). Array items are preserved
        // even if null (matches PG semantics).
        "jsonb_strip_nulls" | "json_strip_nulls" => {
            if args.is_empty() || args.len() > 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            // v7.39 (read01 jsonfuncs.c, PG17) — optional strip_in_arrays:
            // when true, null ELEMENTS of arrays are removed too.
            let strip_in_arrays = matches!(args.get(1), Some(Value::Bool(true)));
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.37 D.49 — accept a TEXT arg (PG casts an unknown-type string
                // literal to jsonb).
                Value::Json(s) | Value::Text(s) => {
                    let mut parsed =
                        crate::json::parse(s).map_err(|e| EvalError::TypeMismatch {
                            detail: format!("{name}(): JSON parse failed: {e}"),
                        })?;
                    fn strip(v: &mut crate::json::JsonValue, in_arrays: bool) {
                        match v {
                            crate::json::JsonValue::Object(members) => {
                                members.retain(
                                    |(_, val)| !matches!(val, crate::json::JsonValue::Null),
                                );
                                for (_, val) in members.iter_mut() {
                                    strip(val, in_arrays);
                                }
                            }
                            crate::json::JsonValue::Array(items) => {
                                if in_arrays {
                                    items.retain(
                                        |it| !matches!(it, crate::json::JsonValue::Null),
                                    );
                                }
                                for it in items.iter_mut() {
                                    strip(it, in_arrays);
                                }
                            }
                            _ => {}
                        }
                    }
                    strip(&mut parsed, strip_in_arrays);
                    fn write_json(v: &crate::json::JsonValue, out: &mut alloc::string::String) {
                        use core::fmt::Write;
                        match v {
                            crate::json::JsonValue::Null => out.push_str("null"),
                            crate::json::JsonValue::Bool(true) => out.push_str("true"),
                            crate::json::JsonValue::Bool(false) => out.push_str("false"),
                            crate::json::JsonValue::Number(x) => {
                                let _ = write!(out, "{x}");
                            }
                            crate::json::JsonValue::NumberText(s) => out.push_str(s),
                            crate::json::JsonValue::String(s) => {
                                out.push('"');
                                for c in s.chars() {
                                    match c {
                                        '"' => out.push_str("\\\""),
                                        '\\' => out.push_str("\\\\"),
                                        '\n' => out.push_str("\\n"),
                                        '\r' => out.push_str("\\r"),
                                        '\t' => out.push_str("\\t"),
                                        c if (c as u32) < 0x20 => {
                                            let _ = write!(out, "\\u{:04x}", c as u32);
                                        }
                                        c => out.push(c),
                                    }
                                }
                                out.push('"');
                            }
                            crate::json::JsonValue::Array(items) => {
                                out.push('[');
                                for (i, it) in items.iter().enumerate() {
                                    if i > 0 {
                                        out.push(',');
                                    }
                                    write_json(it, out);
                                }
                                out.push(']');
                            }
                            crate::json::JsonValue::Object(entries) => {
                                out.push('{');
                                for (i, (k, val)) in entries.iter().enumerate() {
                                    if i > 0 {
                                        out.push(',');
                                    }
                                    write_json(
                                        &crate::json::JsonValue::String(k.clone()),
                                        out,
                                    );
                                    out.push(':');
                                    write_json(val, out);
                                }
                                out.push('}');
                            }
                        }
                    }
                    let mut out = alloc::string::String::new();
                    write_json(&parsed, &mut out);
                    let result = Value::json(out);
                    // jsonb_strip_nulls yields canonical jsonb.
                    if name == "jsonb_strip_nulls" {
                        Ok(crate::json::canonicalize_value(result))
                    } else {
                        Ok(result)
                    }
                }
                other => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "{name}() needs jsonb, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — jsonb_pretty(jsonb) returns
        // pretty-printed JSON text. Walks the parsed tree and
        // re-emits with 2-space indent + newlines between object /
        // array members.
        // "json_pretty" is MySQL's spelling.
        "jsonb_pretty" | "json_pretty" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // Text accepted alongside Json so string-literal
                // arguments (MySQL json_pretty spelling) reach it.
                Value::Json(s) | Value::Text(s) => {
                    let parsed = crate::json::parse(s).map_err(|e| EvalError::TypeMismatch {
                        detail: format!("jsonb_pretty(): JSON parse failed: {e}"),
                    })?;
                    // v7.40.0 — the two spellings indent differently, and
                    // the width is part of the output a test compares.
                    // Measured: PostgreSQL 18.6's `jsonb_pretty` uses
                    // four spaces, MySQL 9.7.2's `JSON_PRETTY` uses two.
                    // SPG used four for both.
                    let unit = if name == "json_pretty" { "  " } else { "    " };
                    fn pretty(
                        v: &crate::json::JsonValue,
                        indent: usize,
                        unit: &str,
                    ) -> alloc::string::String {
                        use alloc::string::String;
                        let pad = unit.repeat(indent);
                        let pad_next = unit.repeat(indent + 1);
                        match v {
                            crate::json::JsonValue::Null => "null".into(),
                            crate::json::JsonValue::Bool(b) => {
                                if *b { "true".into() } else { "false".into() }
                            }
                            crate::json::JsonValue::Number(n) => alloc::format!("{n}"),
                            crate::json::JsonValue::NumberText(s) => s.clone(),
                            crate::json::JsonValue::String(s) => {
                                let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
                                alloc::format!("\"{escaped}\"")
                            }
                            crate::json::JsonValue::Array(items) => {
                                if items.is_empty() {
                                    return "[]".into();
                                }
                                let mut out = String::from("[\n");
                                for (i, item) in items.iter().enumerate() {
                                    out.push_str(&pad_next);
                                    out.push_str(&pretty(item, indent + 1, unit));
                                    if i + 1 < items.len() {
                                        out.push(',');
                                    }
                                    out.push('\n');
                                }
                                out.push_str(&pad);
                                out.push(']');
                                out
                            }
                            crate::json::JsonValue::Object(members) => {
                                if members.is_empty() {
                                    return "{}".into();
                                }
                                let mut out = String::from("{\n");
                                for (i, (k, v)) in members.iter().enumerate() {
                                    let key_escaped =
                                        k.replace('\\', "\\\\").replace('"', "\\\"");
                                    out.push_str(&pad_next);
                                    out.push_str(&alloc::format!("\"{key_escaped}\": "));
                                    out.push_str(&pretty(v, indent + 1, unit));
                                    if i + 1 < members.len() {
                                        out.push(',');
                                    }
                                    out.push('\n');
                                }
                                out.push_str(&pad);
                                out.push('}');
                                out
                            }
                        }
                    }
                    Ok(Value::text(pretty(&parsed, 0, unit)))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "jsonb_pretty() needs jsonb, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — jsonb_typeof / json_typeof
        // returns PG's canonical type-name text for a jsonb/json
        // value: 'object' / 'array' / 'string' / 'number' /
        // 'boolean' / 'null'. Return NULL for SQL NULL input
        // (not JSON null — that returns text 'null').
        "jsonb_typeof" | "json_typeof" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.37 D.49 — accept a TEXT arg (PG casts an unknown-type string
                // literal to jsonb).
                Value::Json(s) | Value::Text(s) => {
                    let trimmed = s.trim_start();
                    let type_name = if let Some(first) = trimmed.chars().next() {
                        match first {
                            '{' => "object",
                            '[' => "array",
                            '"' => "string",
                            't' | 'f' => "boolean",
                            'n' => "null",
                            '-' | '0'..='9' => "number",
                            _ => "null",
                        }
                    } else {
                        "null"
                    };
                    Ok(Value::text(alloc::string::String::from(type_name)))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "{name}() needs jsonb/json, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — jsonb_array_length /
        // json_array_length returns the element count of a JSON
        // array. Errors on non-array input (matches PG). NULL
        // passthrough.
        "jsonb_array_length" | "json_array_length" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.37 D.49 — accept a TEXT arg too: PG implicitly casts an
                // unknown-type string literal (`jsonb_array_length('[1,2]')`) to
                // jsonb. Other jsonb builtins here already accept `Json | Text`.
                Value::Json(s) | Value::Text(s) => {
                    let parsed = crate::json::parse(s).map_err(|e| {
                        EvalError::TypeMismatch {
                            detail: format!("{name}(): JSON parse failed: {e}"),
                        }
                    })?;
                    match parsed {
                        crate::json::JsonValue::Array(arr) => {
                            Ok(Value::Int(arr.len() as i32))
                        }
                        // v7.39 (read01 jsonfuncs.c) — PG: scalar vs
                        // non-array wording (22023).
                        crate::json::JsonValue::Object(_) => Err(EvalError::TypeMismatch {
                            detail: alloc::string::String::from(
                                "cannot get array length of a non-array",
                            ),
                        }),
                        _ => Err(EvalError::TypeMismatch {
                            detail: alloc::string::String::from(
                                "cannot get array length of a scalar",
                            ),
                        }),
                    }
                }
                other => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "{name}() needs jsonb/json, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — jsonb_array_elements[_text] /
        // json_array_elements[_text] scalar surface: returns the
        // array elements as a TextArray (same precedent as
        // jsonb_object_keys). The parser rewrites the FROM-clause
        // SRF form into `unnest(<this>(arg))`, so `SELECT * FROM
        // jsonb_array_elements('[…]')` emits one row per element.
        // `_text`: JSON null → SQL NULL, scalars → lexeme; plain:
        // every element as compact JSON text.
        "jsonb_array_elements"
        | "json_array_elements"
        | "jsonb_array_elements_text"
        | "json_array_elements_text" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) {
                return Ok(Value::Null);
            }
            let as_text = name.ends_with("_text");
            let items = crate::json::array_element_rows(&args[0], as_text, name)?;
            Ok(Value::TextArray(items))
        }
        // v7.37.17 (17.6 siblings) — pg_column_size(v) returns the
        // storage size of a value in bytes. Real implementation for
        // the value types SPG carries in-line (int / bigint / float /
        // text / bytea / bool / null); the value tree doesn't yet
        // carry TOAST length so composite/array types get their
        // ser bytes size approximation via alloc::format.
        "pg_column_size" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("pg_column_size"), types: arg_type_list(args) });
            }
            let size = match &args[0] {
                Value::Null => 0i32,
                Value::Bool(_) => 1,
                Value::SmallInt(_) => 2,
                Value::Int(_) => 4,
                Value::BigInt(_) => 8,
                Value::Float(_) => 8,
                // v7.40.11 — the fixed-width types, measured on PG 18.6
                // rather than approximated.
                //
                // These fell through to the `{:?}` fallback below, which
                // is the LENGTH OF A RUST DEBUG STRING. `uuid` answered
                // 58 — that is `Uuid([0, 0, …, 1])` plus four — against
                // PostgreSQL's 16, and `timestamptz` 31 against 8.
                //
                // Reported against 7.40.9: `sum(pg_column_size(col))` is
                // the ordinary way to size a column before a migration,
                // and it over-reported `uuid` by 3.6x and `timestamptz`
                // by 3.9x. The catalog's own `typlen` said 16 and 8 in
                // the same build, so the two disagreed about one fact.
                //
                // It also leaked the internal representation into a
                // user-facing number, which is the same class as the
                // `UuidArray([Some([0, …]))` that appeared in an error
                // message the same round.
                Value::Real(_) => 4,
                Value::Uuid(_) => 16,
                Value::Timestamp(_) => 8,
                Value::Date(_) => 4,
                Value::Time(_) => 8,
                Value::TimeTz { .. } => 12,
                Value::Interval { .. } => 16,
                Value::Numeric { scaled, scale, .. } => {
                    // PG stores numeric in base-10000 groups: a 6-byte
                    // short header plus two bytes per group. Measured:
                    // 0 -> 6, 1 -> 8, 1.5 -> 10, 12345 -> 10, and a
                    // thirty-digit integer -> 22.
                    numeric_column_size(*scaled, *scale)
                }
                Value::Text(s) => {
                    // PG includes the 4-byte length header for varlena.
                    (s.len() as i32).saturating_add(4)
                }
                Value::Bytes(b) => (b.len() as i32).saturating_add(4),
                Value::Json(s) => (s.len() as i32).saturating_add(4),
                other => {
                    // Fallback: format the value to estimate byte size
                    // (composite / array / range). Every type whose
                    // width is FIXED is named above; anything reaching
                    // here is variable-width and this is an estimate,
                    // which is what the comment on this arm has always
                    // said and what the arms above stopped it claiming
                    // about types that have an exact answer.
                    let s = alloc::format!("{other:?}");
                    (s.len() as i32).saturating_add(4)
                }
            };
            Ok(Value::Int(size))
        }
        // v7.37.17 (17.6 siblings) — pg_column_compression(v) — was
        // added in PG 14. SPG doesn't yet run per-column compression;
        // pg_dump / monitoring queries commonly emit this alongside
        // pg_column_size. Returns 'p' (plain) for text-like values,
        // NULL for others.
        "pg_column_compression" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("pg_column_compression"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Text(_) | Value::Bytes(_) => Ok(Value::text::<String>("plain".into())),
                _ => Ok(Value::Null),
            }
        }
        // v7.37.17 (17.6 siblings) — pg_relation_filepath /
        // pg_relation_filenode probes used by monitoring exporters.
        // SPG uses a segment-id + tier scheme, not PG's on-disk
        // filepath — the returned value is a virtual "spg://<name>"
        // marker so exporters can display something (real filepath
        // would leak the segment store to callers, which is not
        // meaningful outside the engine).
        "pg_relation_filepath" => Ok(Value::text::<String>("spg://storage".into())),
        // v7.39 (round 518) — was a constant 0, so a dropped relation's oid
        // reported a filenode. PG answers NULL when the oid names nothing.
        "pg_relation_filenode" => match args.first() {
            Some(Value::Null) | None => Ok(Value::Null),
            Some(v) => {
                let oid = match v {
                    Value::Int(n) => i64::from(*n),
                    Value::BigInt(n) => *n,
                    // A resolved regclass names a real relation — see the
                    // visibility probes above.
                    Value::RegClass(o, _) => return Ok(Value::BigInt(*o)),
                    _ => return Ok(Value::Null),
                };
                Ok(if oid_names_something(oid, ctx) {
                    Value::BigInt(oid)
                } else {
                    Value::Null
                })
            }
        },
        // v7.37.17 (17.6 siblings) — pg_get_backend_memory_contexts()
        // / pg_backend_memory_contexts() — return NULL (no memory
        // context tree exposed today). Monitoring queries typically
        // fall back gracefully.
        "pg_get_backend_memory_contexts" | "pg_backend_memory_contexts" => Ok(Value::Null),
        // v7.37.17 (17.6 siblings) — pg_ls_dir / pg_ls_waldir /
        // pg_read_file / pg_read_binary_file — filesystem probes.
        // SPG doesn't expose the underlying store as PG-shaped paths;
        // return NULL. Admin tools that call these get a NULL back
        // instead of an "unknown function" error.
        "pg_ls_dir"
        | "pg_ls_waldir"
        | "pg_ls_logdir"
        | "pg_ls_tmpdir"
        | "pg_ls_archive_statusdir"
        | "pg_read_file"
        | "pg_read_binary_file"
        | "pg_stat_file" => Ok(Value::Null),
        // pg_tablespace_location(oid) — the filesystem path of a
        // tablespace. PG returns '' for the built-in pg_default /
        // pg_global; SPG parse-accepts tablespaces without location
        // semantics, so '' is the honest PG-shaped answer for all.
        "pg_tablespace_location" => match args.first() {
            Some(Value::Null) => Ok(Value::Null),
            _ => Ok(Value::text::<String>(String::new())),
        },
        // pg_tablespace_databases(oid) — SRF of database oids in a
        // tablespace; pg_filenode_relation — filenode → regclass.
        // NULL for the scalar surface.
        "pg_tablespace_databases" | "pg_filenode_relation" => Ok(Value::Null),
        // pageinspect extension surface — raw page readers used in
        // corruption forensics. SPG's storage is not page-organized
        // the way PG's heap is; NULL keeps forensic runbooks
        // parse-through (SPG's own equivalent is pg_amcheck's
        // verify_heapam / bt_index_check which ARE real here).
        "get_raw_page"
        | "page_header"
        | "page_checksum"
        | "fsm_page_contents"
        | "heap_page_items"
        | "heap_page_item_attrs"
        | "heap_tuple_infomask_flags"
        | "bt_metap"
        | "bt_page_stats"
        | "bt_page_items"
        | "bt_multi_page_stats"
        | "brin_page_type"
        | "brin_metapage_info"
        | "brin_revmap_data"
        | "brin_page_items"
        | "gin_metapage_info"
        | "gin_page_opaque_info"
        | "gin_leafpage_items"
        | "gist_page_opaque_info"
        | "gist_page_items"
        | "gist_page_items_bytea"
        | "hash_page_type"
        | "hash_page_stats"
        | "hash_page_items"
        | "hash_bitmap_info"
        | "hash_metapage_info" => Ok(Value::Null),
        // pgstattuple / pg_prewarm / pg_buffercache extension
        // probes. pgstattuple's record surface → NULL; pg_relpages
        // and pg_prewarm return counts → 0 (SPG has no PG-shaped
        // page cache to report or warm).
        "pgstattuple"
        | "pgstattuple_approx"
        | "pgstatindex"
        | "pgstatginindex"
        | "pgstathashindex"
        | "pg_buffercache_summary"
        | "pg_buffercache_usage_counts"
        | "pg_buffercache_evict" => Ok(Value::Null),
        "pg_prewarm" => Ok(Value::BigInt(0)),
        // pg_relpages — same 8 KiB-page meter pg_class.relpages
        // reports (hot_bytes / 8192).
        "pg_relpages" => {
            let name_arg = match args.first() {
                None | Some(Value::Null) => return Ok(Value::Null),
                Some(Value::Text(s)) => s.as_ref(),
                Some(_) => return Ok(Value::BigInt(0)),
            };
            let Some(cat) = ctx.catalog else {
                return Ok(Value::BigInt(0));
            };
            // 9.0.1 (C9) — a written name becomes the KEY the registries are
            // keyed by. Stripping only a leading `public.` is the
            // single-schema rule, under which every `sa.x` missed.
            let bare = spg_sql::namespace::key_from_text(name_arg);
            let bare = bare.as_str();
            match cat.get(bare) {
                Some(t) => {
                    Ok(Value::BigInt(t.hot_bytes().div_ceil(8192) as i64))
                }
                None => Ok(Value::Null),
            }
        }
        // v7.37.17 (17.6 siblings) — factorial(smallint | int | bigint)
        // returns n! as NUMERIC. v7.39 (round 771 audit) — measured
        // identical to PG18 (factorial(21) answers the exact numeric;
        // the old note claimed a BIGINT overflow at 20 that no longer
        // exists). Negative n = error, PG's sentence.
        "factorial" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("factorial"), types: arg_type_list(args) });
            }
            let n = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::SmallInt(x) => i64::from(*x),
                Value::Int(x) => i64::from(*x),
                Value::BigInt(x) => *x,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "factorial() needs integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if n < 0 {
                return Err(EvalError::TypeMismatch {
                    detail: "factorial of a negative number is undefined".into(),
                });
            }
            // v7.38 (read01) — PG's factorial returns NUMERIC, so it is exact
            // well past `20!` (the last value that fits a bigint). Accumulate
            // the product in BigNumeric; the result demotes to a plain Numeric
            // when it still fits i128.
            let mut acc = spg_storage::bignum::BigNumeric::from_i128(1, 0);
            for k in 2..=n {
                acc = acc.mul(&spg_storage::bignum::BigNumeric::from_i128(i128::from(k), 0));
            }
            Ok(crate::eval::binop::bignum_to_value(acc))
        }
        // v7.37.17 (17.6 siblings) — width_bucket(operand, low,
        // high, count) returns the bucket number that a value would
        // fall in given a histogram of `count` equal-width buckets
        // over [low, high]. Values < low return 0; values >= high
        // return count+1 (matches PG semantics).
        "width_bucket" => {
            // v7.38 (read01) — the array form
            // `width_bucket(operand, thresholds[])` returns the number of
            // (ascending-sorted) thresholds ≤ operand, i.e. the bucket the
            // operand falls into. NULL element thresholds are skipped.
            if args.len() == 2 {
                if args.iter().any(|v| matches!(v, Value::Null)) {
                    return Ok(Value::Null);
                }
                let op = value_to_f64(&args[0]).ok_or_else(|| EvalError::TypeMismatch {
                    detail: "width_bucket(): operand must be numeric".into(),
                })?;
                let Some(n) = array_len(&args[1]) else {
                    return Err(EvalError::TypeMismatch {
                        detail: "width_bucket(): second argument must be a numeric array".into(),
                    });
                };
                // An inline `ARRAY[1.0, 3.0, …]` of bare decimals is
                // inferred as a TEXT[], so parse text thresholds too.
                let as_f64 = |v: &Value| -> Option<f64> {
                    value_to_f64(v).or_else(|| match v {
                        Value::Text(s) => s.trim().parse::<f64>().ok(),
                        _ => None,
                    })
                };
                let mut bucket = 0i32;
                for i in 0..n {
                    let elem = array_element_at(&args[1], i).unwrap_or(Value::Null);
                    if let Some(t) = as_f64(&elem)
                        && op >= t
                    {
                        bucket += 1;
                    }
                }
                return Ok(Value::Int(bucket));
            }
            if args.len() != 4 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("width_bucket"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let op = value_to_f64(&args[0]).ok_or_else(|| EvalError::TypeMismatch {
                detail: "width_bucket(): operand must be numeric".into(),
            })?;
            let low = value_to_f64(&args[1]).ok_or_else(|| EvalError::TypeMismatch {
                detail: "width_bucket(): low must be numeric".into(),
            })?;
            let high = value_to_f64(&args[2]).ok_or_else(|| EvalError::TypeMismatch {
                detail: "width_bucket(): high must be numeric".into(),
            })?;
            let count = match &args[3] {
                Value::SmallInt(n) => i64::from(*n),
                Value::Int(n) => i64::from(*n),
                Value::BigInt(n) => *n,
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "width_bucket(): count must be integer".into(),
                    });
                }
            };
            if count <= 0 {
                return Err(EvalError::TypeMismatch {
                    detail: "width_bucket(): count must be > 0".into(),
                });
            }
            if low == high {
                return Err(EvalError::TypeMismatch {
                    detail: "width_bucket(): low must differ from high".into(),
                });
            }
            // PG allows low > high by inverting the direction; we
            // do the same via a simple compare-and-scale.
            let (lo, hi, ascending) = if low < high {
                (low, high, true)
            } else {
                (high, low, false)
            };
            if op < lo {
                return Ok(Value::Int(if ascending { 0 } else { count as i32 + 1 }));
            }
            if op >= hi {
                return Ok(Value::Int(if ascending { count as i32 + 1 } else { 0 }));
            }
            let frac = (op - lo) / (hi - lo);
            let bucket = (frac * (count as f64)) as i64 + 1;
            let bucket = if ascending {
                bucket
            } else {
                count - bucket + 1
            };
            Ok(Value::Int(bucket as i32))
        }
        // v7.39 (round 396) — MySQL `CHAR(n1, n2, …)`: each integer's
        // big-endian minimal bytes (≥1), concatenated into a binary string;
        // NULL args are skipped and a float / decimal arg rounds. `CHAR(72,
        // 73)` is 'HI', `CHAR(256)` is 0x0100. A binary string renders
        // latin1 under the dialect. PG has no `char()` function.
        "char" if ctx.mysql_dialect => {
            let mut out: Vec<u8> = Vec::new();
            for a in args {
                #[allow(clippy::cast_possible_truncation)]
                let n: i64 = match a {
                    Value::Null => continue,
                    Value::SmallInt(x) => i64::from(*x),
                    Value::Int(x) => i64::from(*x),
                    Value::BigInt(x) => *x,
                    Value::Float(x) => x.round() as i64,
                    Value::Real(x) => f64::from(*x).round() as i64,
                    #[allow(clippy::cast_precision_loss)]
                    Value::Numeric { scaled, scale, .. } => {
                        (*scaled as f64 / 10f64.powi(i32::from(*scale))).round() as i64
                    }
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "char() needs integer args, got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                };
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let be = (n as u32).to_be_bytes();
                let start = be.iter().position(|&b| b != 0).unwrap_or(3);
                out.extend_from_slice(&be[start..]);
            }
            Ok(Value::bytes(out))
        }
        // v7.37.17 (17.6 siblings) — chr(int) / ascii(text) /
        // initcap(text). PG-standard string builders.
        "chr" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("chr"), types: arg_type_list(args) });
            }
            // v7.39 (read01 oracle_compat.c) — PG's chr errors: chr(0) is
            // "null character not permitted" (54000-adjacent 22P02-shaped);
            // beyond U+10FFFF is "requested character too large for
            // encoding: %d".
            let n = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Int(n) => i64::from(*n),
                Value::BigInt(n) => *n,
                Value::SmallInt(n) => i64::from(*n),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "chr() needs integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if n == 0 {
                return Err(EvalError::TypeMismatch {
                    detail: "null character not permitted".into(),
                });
            }
            let ch = u32::try_from(n)
                .ok()
                .and_then(char::from_u32)
                .ok_or_else(|| EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "requested character too large for encoding: {n}"
                    ),
                })?;
            let mut s = alloc::string::String::new();
            s.push(ch);
            Ok(Value::text(s))
        }
        "ascii" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("ascii"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Text(s) => {
                    // PG: ascii('') is 0 (no first character), not an error.
                    Ok(Value::Int(s.chars().next().map_or(0, |ch| ch as i32)))
                }
                // v7.39 (read01 char.c) — ascii("char") is the byte value.
                // 9.0.0 — signed; see the cast arm.
                Value::Char1(b) => Ok(Value::Int(i32::from(*b as i8))),
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "ascii() needs text, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        "initcap" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("initcap"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Text(s) => {
                    // PG semantics: capitalize first char of every
                    // word, lowercase the rest. Word boundary = any
                    // non-alphanumeric transition.
                    let mut out = alloc::string::String::with_capacity(s.len());
                    let mut at_word_start = true;
                    for ch in s.chars() {
                        if ch.is_alphanumeric() {
                            if at_word_start {
                                for c in ch.to_uppercase() {
                                    out.push(c);
                                }
                                at_word_start = false;
                            } else {
                                for c in ch.to_lowercase() {
                                    out.push(c);
                                }
                            }
                        } else {
                            out.push(ch);
                            at_word_start = true;
                        }
                    }
                    Ok(Value::text(out))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "initcap() needs text, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — PG math functions.
        //
        // ln(x)     — natural log
        // log(x)    — log base 10 (PG default)
        // log10(x)  — explicit log base 10
        // log(b, x) — log base b (two-arg form)
        // exp(x)    — e^x
        // cbrt(x)   — cube root
        // pi()      — π
        // gcd(a, b) — greatest common divisor (BIGINT)
        // lcm(a, b) — least common multiple (BIGINT)
        // radians(x) / degrees(x)
        "ln" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("ln"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.38 (S1.1b) — ln(numeric) is exact NUMERIC in PG (~16
                // significant digits), computed via BigNumeric. int / float8
                // args stay on the double path below.
                v @ (Value::Numeric { kind: spg_storage::NumericKind::Finite, .. }
                | Value::NumericBig(_)) => {
                    let big = crate::eval::binop::value_to_bignum(v)
                        .ok_or_else(|| EvalError::TypeMismatch { detail: "ln(): numeric".into() })?;
                    check_log_domain(&big)?;
                    big.ln()
                        .map(crate::eval::binop::bignum_to_value)
                        .ok_or_else(|| EvalError::TypeMismatch {
                            detail: "ln(): numeric".into(),
                        })
                }
                v => {
                    let x = value_to_f64(v).ok_or_else(|| EvalError::TypeMismatch {
                        detail: alloc::format!("ln() needs numeric, got {}", crate::conversions::pg_type_name_for_error_opt(v.data_type())),
                    })?;
                    if x == 0.0 {
                        return Err(EvalError::TypeMismatch {
                            detail: "cannot take logarithm of zero".into(),
                        });
                    }
                    if x < 0.0 {
                        return Err(EvalError::TypeMismatch {
                            detail: "cannot take logarithm of a negative number".into(),
                        });
                    }
                    Ok(Value::Float(f64_ln(x)))
                }
            }
        }
        "log" | "log10" => {
            let arg_count = args.len();
            if arg_count == 1 {
                match &args[0] {
                    Value::Null => Ok(Value::Null),
                    // v7.38 (read01) — log(numeric) / log10(numeric) is exact
                    // NUMERIC in PG (an integer argument keeps the double
                    // overload: `log(100)` → 2, `log(100.0)` → 2.0000000000000000).
                    v @ (Value::Numeric { kind: spg_storage::NumericKind::Finite, .. }
                    | Value::NumericBig(_)) => {
                        let big = crate::eval::binop::value_to_bignum(v).ok_or_else(|| {
                            EvalError::TypeMismatch { detail: "log(): numeric".into() }
                        })?;
                        check_log_domain(&big)?;
                        big.log10().map(crate::eval::binop::bignum_to_value).ok_or(
                            EvalError::TypeMismatch {
                                detail: "log(): cannot take logarithm".into(),
                            },
                        )
                    }
                    v => {
                        let x = value_to_f64(v).ok_or_else(|| EvalError::TypeMismatch {
                            detail: alloc::format!("{name}() needs numeric, got {}", crate::conversions::pg_type_name_for_error_opt(v.data_type())),
                        })?;
                        if x == 0.0 {
                            return Err(EvalError::TypeMismatch {
                                detail: "cannot take logarithm of zero".into(),
                            });
                        }
                        if x < 0.0 {
                            return Err(EvalError::TypeMismatch {
                                detail: "cannot take logarithm of a negative number".into(),
                            });
                        }
                        // PG's log(x) / log10(x) is the dedicated
                        // base-10 log — use libm::log10 (matching PG's
                        // C libm) so exact powers of ten land on whole
                        // numbers (log10(1000) = 3, not the
                        // 2.9999999999999996 that ln(x)/ln(10) yields).
                        Ok(Value::Float(libm::log10(x)))
                    }
                }
            } else if arg_count == 2 {
                if args.iter().any(|v| matches!(v, Value::Null)) {
                    return Ok(Value::Null);
                }
                // v7.38 (read01) — PG's two-argument `log(base, x)` has only a
                // NUMERIC overload, so integer arguments are numeric too
                // (`log(2, 8)` → 3.0000000000000000). A float operand keeps the
                // double path below (PG rejects it; SPG stays permissive).
                let is_float = |v: &Value| matches!(v, Value::Float(_) | Value::Real(_));
                if !is_float(&args[0]) && !is_float(&args[1]) {
                    if let (Some(base), Some(x)) = (
                        crate::eval::binop::value_to_bignum(&args[0]),
                        crate::eval::binop::value_to_bignum(&args[1]),
                    ) {
                        check_log_domain(&base)?;
                        check_log_domain(&x)?;
                        // A base of 1 makes ln(base) zero → PG "division by zero".
                        return x
                            .log_base(&base)
                            .map(crate::eval::binop::bignum_to_value)
                            .ok_or_else(|| EvalError::DivisionByZero);
                    }
                }
                let b = value_to_f64(&args[0]).ok_or_else(|| EvalError::TypeMismatch {
                    detail: "log(base, x) needs numeric base".into(),
                })?;
                let x = value_to_f64(&args[1]).ok_or_else(|| EvalError::TypeMismatch {
                    detail: "log(base, x) needs numeric x".into(),
                })?;
                if b <= 0.0 || b == 1.0 || x <= 0.0 {
                    return Err(EvalError::TypeMismatch {
                        detail: "log(): base must be > 0 and != 1, x must be > 0".into(),
                    });
                }
                Ok(Value::Float(f64_ln(x) / f64_ln(b)))
            } else {
                Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) })
            }
        }
        "exp" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("exp"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.38 (S1.1b) — exp(numeric) is exact NUMERIC in PG.
                v @ (Value::Numeric { kind: spg_storage::NumericKind::Finite, .. }
                | Value::NumericBig(_)) => {
                    let big = crate::eval::binop::value_to_bignum(v).ok_or_else(|| {
                        EvalError::TypeMismatch { detail: "exp(): numeric".into() }
                    })?;
                    Ok(crate::eval::binop::bignum_to_value(big.exp()))
                }
                v => {
                    let x = value_to_f64(v).ok_or_else(|| EvalError::TypeMismatch {
                        detail: alloc::format!("exp() needs numeric, got {}", crate::conversions::pg_type_name_for_error_opt(v.data_type())),
                    })?;
                    Ok(Value::Float(f64_exp(x)))
                }
            }
        }
        "cbrt" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("cbrt"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                v => {
                    let x = value_to_f64(v).ok_or_else(|| EvalError::TypeMismatch {
                        detail: alloc::format!("cbrt() needs numeric, got {}", crate::conversions::pg_type_name_for_error_opt(v.data_type())),
                    })?;
                    // libm::cbrt is the accurate C-libm cube root PG
                    // itself calls — it round-trips perfect cubes
                    // exactly (cbrt(27) = 3, not 3.0000000000000004 as
                    // the exp(ln(|x|)/3) approximation gave) and handles
                    // the sign of negative inputs natively.
                    Ok(Value::Float(libm::cbrt(x)))
                }
            }
        }
        "pi" => {
            if !args.is_empty() {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("pi"), types: arg_type_list(args) });
            }
            Ok(Value::Float(core::f64::consts::PI))
        }
        // point(x, y) — the geometric-point constructor.
        // v7.39 (read01 geo) — point(box) is the box centre; point(circle)
        // is its centre; point(lseg) the midpoint. The 2-arg form is
        // point(x, y).
        "point" if args.len() == 1 => match &args[0] {
            Value::Null => Ok(Value::Null),
            Value::PgBox(ur, ll) => Ok(Value::Point(spg_storage::Point2D {
                x: (ur.x + ll.x) / 2.0,
                y: (ur.y + ll.y) / 2.0,
            })),
            Value::Circle { center, .. } => Ok(Value::Point(*center)),
            Value::Lseg(a, b) => Ok(Value::Point(spg_storage::Point2D {
                x: (a.x + b.x) / 2.0,
                y: (a.y + b.y) / 2.0,
            })),
            v => Err(EvalError::TypeMismatch {
                detail: alloc::format!("point() not defined for {}", crate::conversions::pg_type_name_for_error_opt(v.data_type())),
            }),
        },
        "point" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("point"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let x = value_to_f64(&args[0]).ok_or_else(|| EvalError::TypeMismatch {
                detail: "point() needs numeric x".into(),
            })?;
            let y = value_to_f64(&args[1]).ok_or_else(|| EvalError::TypeMismatch {
                detail: "point() needs numeric y".into(),
            })?;
            Ok(Value::Point(spg_storage::Point2D { x, y }))
        }
        // v7.38 (read01) — two-argument geometric constructors (PG). The
        // one-argument spellings (`circle('<...>')`) fall through to the
        // function-style typecast instead.
        "circle" if args.len() == 2 => {
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let Value::Point(center) = &args[0] else {
                return Err(EvalError::TypeMismatch {
                    detail: "circle(point, radius) needs a point centre".into(),
                });
            };
            let radius = value_to_f64(&args[1]).ok_or_else(|| EvalError::TypeMismatch {
                detail: "circle(point, radius) needs a numeric radius".into(),
            })?;
            Ok(Value::Circle {
                center: *center,
                radius,
            })
        }
        "box" if args.len() == 2 => {
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let (Value::Point(a), Value::Point(b)) = (&args[0], &args[1]) else {
                return Err(EvalError::TypeMismatch {
                    detail: "box(point, point) needs two points".into(),
                });
            };
            // PG stores a box as (upper-right, lower-left).
            let ur = spg_storage::Point2D {
                x: a.x.max(b.x),
                y: a.y.max(b.y),
            };
            let ll = spg_storage::Point2D {
                x: a.x.min(b.x),
                y: a.y.min(b.y),
            };
            Ok(Value::PgBox(ur, ll))
        }
        // v7.39 (read01 geo) — line(point, point): the line Ax+By+C=0
        // through two points (PG normalizes A^2+B^2; a coincident pair
        // errors). We emit the PG-canonical (A,B,C) with A or B = 1.
        "line" if args.len() == 2 => {
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let (Value::Point(p1), Value::Point(p2)) = (&args[0], &args[1]) else {
                return Err(EvalError::TypeMismatch {
                    detail: "line(point, point) needs two points".into(),
                });
            };
            if (p1.x - p2.x).abs() < f64::EPSILON && (p1.y - p2.y).abs() < f64::EPSILON {
                return Err(EvalError::TypeMismatch {
                    detail: "cannot create line from two identical points".into(),
                });
            }
            // Vertical line: x = c → 1*x + 0*y - p1.x = 0.
            let (a, b, c) = if (p1.x - p2.x).abs() < f64::EPSILON {
                (1.0, 0.0, -p1.x)
            } else {
                // slope m; y = m*x + k → m*x - y + k = 0 → A=m, B=-1, C=k.
                let m = (p2.y - p1.y) / (p2.x - p1.x);
                let k = p1.y - m * p1.x;
                (m, -1.0, k)
            };
            Ok(Value::Line { a, b, c })
        }
        "lseg" if args.len() == 2 => {
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let (Value::Point(a), Value::Point(b)) = (&args[0], &args[1]) else {
                return Err(EvalError::TypeMismatch {
                    detail: "lseg(point, point) needs two points".into(),
                });
            };
            Ok(Value::Lseg(*a, *b))
        }
        // v7.38 (read01, T21) — slope(point, point) = (y2-y1)/(x2-x1); a
        // vertical segment yields Infinity (matching PG's float division).
        "slope" if args.len() == 2 => {
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let (Value::Point(a), Value::Point(b)) = (&args[0], &args[1]) else {
                return Err(EvalError::TypeMismatch {
                    detail: "slope(point, point) needs two points".into(),
                });
            };
            Ok(Value::Float((b.y - a.y) / (b.x - a.x)))
        }
        // diagonal(box) — the lseg from the upper-right to the lower-left corner.
        "diagonal" if args.len() == 1 => match &args[0] {
            Value::Null => Ok(Value::Null),
            Value::PgBox(ur, ll) => Ok(Value::Lseg(*ur, *ll)),
            v => Err(EvalError::TypeMismatch {
                detail: alloc::format!("diagonal() not defined for {}", crate::conversions::pg_type_name_for_error_opt(v.data_type())),
            }),
        },
        // bound_box(box, box) — the smallest box enclosing both.
        "bound_box" if args.len() == 2 => {
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let (Value::PgBox(aur, all), Value::PgBox(bur, bll)) = (&args[0], &args[1]) else {
                return Err(EvalError::TypeMismatch {
                    detail: "bound_box(box, box) needs two boxes".into(),
                });
            };
            Ok(Value::PgBox(
                spg_storage::Point2D {
                    x: aur.x.max(bur.x),
                    y: aur.y.max(bur.y),
                },
                spg_storage::Point2D {
                    x: all.x.min(bll.x),
                    y: all.y.min(bll.y),
                },
            ))
        }
        // box(circle) — the largest square inscribed in the circle (corners at
        // centre ± r/√2). Narrowed to a Circle operand so `box('(0,0),(1,1)')`
        // still resolves as a function-style typecast.
        "box" if args.len() == 1 && matches!(&args[0], Value::Circle { .. }) => {
            let Value::Circle { center, radius } = &args[0] else {
                unreachable!()
            };
            let h = radius / core::f64::consts::SQRT_2;
            Ok(Value::PgBox(
                spg_storage::Point2D {
                    x: center.x + h,
                    y: center.y + h,
                },
                spg_storage::Point2D {
                    x: center.x - h,
                    y: center.y - h,
                },
            ))
        }
        // circle(box) — the smallest circle containing the box (centre at the
        // box centre, radius = half the diagonal). Narrowed to a box operand so
        // `circle('<(0,0),5>')` still resolves as a function-style typecast.
        "circle" if args.len() == 1 && matches!(&args[0], Value::PgBox(..)) => {
            let Value::PgBox(ur, ll) = &args[0] else {
                unreachable!()
            };
            let cx = (ur.x + ll.x) / 2.0;
            let cy = (ur.y + ll.y) / 2.0;
            let dx = ur.x - cx;
            let dy = ur.y - cy;
            Ok(Value::Circle {
                center: spg_storage::Point2D { x: cx, y: cy },
                radius: f64_sqrt(dx * dx + dy * dy),
            })
        }
        // npoints(path | polygon) — the vertex count.
        "npoints" if args.len() == 1 => match &args[0] {
            Value::Null => Ok(Value::Null),
            Value::Path { points, .. } => Ok(Value::Int(
                i32::try_from(points.len()).unwrap_or(i32::MAX),
            )),
            Value::Polygon(points) => Ok(Value::Int(
                i32::try_from(points.len()).unwrap_or(i32::MAX),
            )),
            v => Err(EvalError::TypeMismatch {
                detail: alloc::format!("npoints() not defined for {}", crate::conversions::pg_type_name_for_error_opt(v.data_type())),
            }),
        },
        // Geometric accessors over box / circle / lseg. (`length(lseg)` is
        // handled in the `length` arm above, which the text form shares.)
        // v7.39 (round 508) — NULL in, NULL out. These are strict in PG, so
        // `@@ NULL::box` is NULL there; here the guard below only matched a
        // real geometric value, so a NULL operand fell through to the
        // unknown-function arm and the prefix operators that desugar to
        // these (`@@` center, `?-` ishorizontal, `?|` isvertical) answered
        // "function center(unknown) does not exist" instead of NULL.
        "area" | "width" | "height" | "center" | "radius" | "diameter"
        | "isvertical" | "ishorizontal" | "isclosed" | "isopen"
        | "pclose" | "popen"
            if args.len() == 1 && matches!(&args[0], Value::Null) =>
        {
            Ok(Value::Null)
        }
        "area" | "width" | "height" | "center" | "radius" | "diameter"
        | "isvertical" | "ishorizontal" | "isclosed" | "isopen" | "npoints"
        | "pclose" | "popen"
            if args.len() == 1
                && matches!(
                    &args[0],
                    Value::PgBox(..)
                        | Value::Circle { .. }
                        | Value::Lseg(..)
                        | Value::Path { .. }
                        | Value::Polygon(_)
                ) =>
        {
            let pt = |x: f64, y: f64| Value::Point(spg_storage::Point2D { x, y });
            match (name, &args[0]) {
                ("area", Value::PgBox(a, b)) => {
                    Ok(Value::Float((a.x - b.x).abs() * (a.y - b.y).abs()))
                }
                ("area", Value::Circle { radius, .. }) => {
                    Ok(Value::Float(core::f64::consts::PI * radius * radius))
                }
                // v7.39 (read01 geo_ops.c) — path area: shoelace over a
                // CLOSED path (|Σ xᵢyⱼ − yᵢxⱼ| / 2); an open path is NULL.
                ("area", Value::Path { points, closed }) => {
                    if !closed {
                        return Ok(Value::Null);
                    }
                    let n = points.len();
                    let mut acc = 0.0f64;
                    for i in 0..n {
                        let j = (i + 1) % n;
                        acc += points[i].x * points[j].y;
                        acc -= points[i].y * points[j].x;
                    }
                    Ok(Value::Float(acc.abs() / 2.0))
                }
                ("isclosed", Value::Path { closed, .. }) => Ok(Value::Bool(*closed)),
                ("isopen", Value::Path { closed, .. }) => Ok(Value::Bool(!closed)),
                ("npoints", Value::Path { points, .. }) => {
                    Ok(Value::Int(points.len() as i32))
                }
                ("npoints", Value::Polygon(points)) => {
                    Ok(Value::Int(points.len() as i32))
                }
                ("pclose", Value::Path { points, .. }) => Ok(Value::Path {
                    points: points.clone(),
                    closed: true,
                }),
                ("popen", Value::Path { points, .. }) => Ok(Value::Path {
                    points: points.clone(),
                    closed: false,
                }),
                ("width", Value::PgBox(a, b)) => Ok(Value::Float((a.x - b.x).abs())),
                ("height", Value::PgBox(a, b)) => Ok(Value::Float((a.y - b.y).abs())),
                ("center", Value::PgBox(a, b)) => Ok(pt((a.x + b.x) / 2.0, (a.y + b.y) / 2.0)),
                ("center", Value::Circle { center, .. }) => Ok(pt(center.x, center.y)),
                // v7.39 (read01 geo_ops.c) — lseg center = midpoint (the
                // prefix @@ operator desugars here too).
                ("center", Value::Lseg(a, b)) => {
                    Ok(pt((a.x + b.x) / 2.0, (a.y + b.y) / 2.0))
                }
                ("radius", Value::Circle { radius, .. }) => Ok(Value::Float(*radius)),
                ("diameter", Value::Circle { radius, .. }) => Ok(Value::Float(2.0 * radius)),
                ("isvertical", Value::Lseg(a, b)) => Ok(Value::Bool(a.x == b.x)),
                ("ishorizontal", Value::Lseg(a, b)) => Ok(Value::Bool(a.y == b.y)),
                (n, v) => Err(EvalError::TypeMismatch {
                    detail: alloc::format!("{n}() not defined for {}", crate::conversions::pg_type_name_for_error_opt(v.data_type())),
                }),
            }
        }
        // v7.39 (round 510) — the two-POINT spellings. PG carries both:
        // `isvertical(lseg)` and `isvertical(point, point)`, and likewise for
        // horizontal, parallel and perpendicular over two lsegs. Only the
        // one-argument forms existed here. Comparisons use PG's geometric
        // EPSILON, as the one-argument forms and `slope` do.
        // v7.39 (round 517) — `pg_is_other_temp_schema(oid)`. True only for
        // ANOTHER session's temp schema; SPG reaches no such thing by oid,
        // and PG answers false for every ordinary namespace.
        "pg_is_other_temp_schema" if args.len() == 1 => match &args[0] {
            Value::Null => Ok(Value::Null),
            _ => Ok(Value::Bool(false)),
        },
        // v7.39 (round 517) — the `*_is_visible` family psql's `\d` queries
        // call. PG answers NULL for an oid that names nothing, true when the
        // object is on the search path.
        //
        // SPG has a `pg_collation`, so that one is a lookup. It has no
        // `pg_opfamily`, `pg_conversion` or statistics objects at all — so
        // NO oid names one, and NULL is not a stand-in there, it is the
        // answer PG gives for exactly that case.
        "pg_collation_is_visible" if args.len() == 1 => match &args[0] {
            Value::Null => Ok(Value::Null),
            v => {
                let oid = match v {
                    Value::Int(n) => i64::from(*n),
                    Value::BigInt(n) => *n,
                    _ => return Ok(Value::Null),
                };
                let known = ctx.catalog.is_some_and(|_| (100..=1000).contains(&oid));
                Ok(if known { Value::Bool(true) } else { Value::Null })
            }
        },
        "pg_opfamily_is_visible"
        | "pg_conversion_is_visible"
        | "pg_statistics_obj_is_visible"
            if args.len() == 1 =>
        {
            Ok(Value::Null)
        }
        // v7.39 (round 517) — `to_regtypemod('varchar(32)')` is 36. PG packs
        // the modifier into an int32: a length becomes `len + 4`, and a
        // numeric's precision/scale become `(p << 16) | s`, then `+ 4`.
        // Measured: varchar(32) → 36, numeric(10,2) → 655366, a bare type →
        // -1, an unknown type → NULL.
        "to_regtypemod" if args.len() == 1 => match &args[0] {
            Value::Null => Ok(Value::Null),
            v => Ok(type_modifier_of(&crate::eval::value_to_text(v))),
        },
        // v7.39 (round 517) — `xmlconcat2` is the two-argument concatenation
        // behind the `xmlconcat` aggregate; a NULL side is the other side.
        "xmlconcat2" if args.len() == 2 => match (&args[0], &args[1]) {
            (Value::Null, b) => Ok(b.clone().into_owned()),
            (a, Value::Null) => Ok(a.clone().into_owned()),
            (a, b) => Ok(Value::Xml(alloc::borrow::Cow::Owned(alloc::format!(
                "{}{}",
                crate::eval::value_to_text(a),
                crate::eval::value_to_text(b)
            )))),
        },
        // v7.39 (round 517) — is a transaction id visible in a snapshot?
        // `xmin:xmax:xip_list`: below xmin is visible, at or above xmax is
        // not, and in between it is visible unless it is in the in-progress
        // list. Measured: (5,'10:20:') true, (15,'10:20:') true,
        // (15,'10:20:15') false.
        "txid_visible_in_snapshot" | "pg_visible_in_snapshot" if args.len() == 2 => {
            match (&args[0], &args[1]) {
                (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
                (xid, snap) => {
                    let x = match xid {
                        Value::BigInt(n) => *n,
                        Value::Int(n) => i64::from(*n),
                        _ => return Ok(Value::Null),
                    };
                    let t = crate::eval::value_to_text(snap);
                    let mut it = t.splitn(3, ':');
                    let (Some(xmin), Some(xmax), Some(xip)) = (it.next(), it.next(), it.next())
                    else {
                        return Ok(Value::Null);
                    };
                    let (Ok(xmin), Ok(xmax)) = (xmin.parse::<i64>(), xmax.parse::<i64>()) else {
                        return Ok(Value::Null);
                    };
                    let in_progress = xip
                        .split(',')
                        .filter(|p| !p.is_empty())
                        .any(|p| p.trim().parse::<i64>() == Ok(x));
                    Ok(Value::Bool(x < xmin || (x < xmax && !in_progress)))
                }
            }
        }
        // v7.39 (round 516) — the function spellings of `?||` and `?-|`.
        // PG carries both, and a generated view writes the function.
        "isparallel" | "isperp" if args.len() == 2 => {
            match (&args[0], &args[1]) {
                (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
                (a, b) => crate::eval::binop::apply_binary(
                    if name == "isparallel" {
                        spg_sql::ast::BinOp::GeomParallel
                    } else {
                        spg_sql::ast::BinOp::GeomPerp
                    },
                    a.clone().into_owned(),
                    b.clone().into_owned(),
                ),
            }
        }
        // v7.39 (round 516) — `to_regcollation` is the regcollation cast
        // that answers NULL instead of raising when the name resolves to
        // nothing, like the rest of the `to_reg*` family.
        "to_regcollation" if args.len() == 1 => match &args[0] {
            Value::Null => Ok(Value::Null),
            v => Ok(crate::eval::cast::cast_value(
                v.clone().into_owned(),
                spg_sql::ast::CastTarget::Named(alloc::string::String::from("regcollation")),
            )
            .unwrap_or(Value::Null)),
        },
        // v7.39 (round 516) — is every code point in the string ASSIGNED in
        // Unicode? Rust's `char` cannot hold a surrogate or a value past
        // U+10FFFF, so what is left to reject is the noncharacter and
        // unassigned-plane space PG checks.
        "unicode_assigned" if args.len() == 1 => match &args[0] {
            Value::Null => Ok(Value::Null),
            v => {
                let t = crate::eval::value_to_text(v);
                Ok(Value::Bool(t.chars().all(|c| {
                    let n = c as u32;
                    // Noncharacters: U+FDD0..U+FDEF and the last two of
                    // every plane.
                    !(0xFDD0..=0xFDEF).contains(&n) && (n & 0xFFFE) != 0xFFFE
                })))
            }
        },
        "isvertical" | "ishorizontal" if args.len() == 2 => {
            const EPS: f64 = 1.0e-6;
            match (&args[0], &args[1]) {
                (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
                (Value::Point(a), Value::Point(b)) => Ok(Value::Bool(if name == "isvertical" {
                    (a.x - b.x).abs() <= EPS
                } else {
                    (a.y - b.y).abs() <= EPS
                })),
                (a, b) => Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) }),
            }
        }
        // v7.39 (read01 geo_ops.c) — slope of two points: PG's point_sl
        // returns Infinity for a vertical pair (or coincident points, via
        // the epsilon-equal x test) and 0 for a horizontal pair; the
        // comparisons use PG's geometric EPSILON (1e-6).
        "slope"
            if args.len() == 2
                && matches!(&args[0], Value::Point(_))
                && matches!(&args[1], Value::Point(_)) =>
        {
            let (Value::Point(p1), Value::Point(p2)) = (&args[0], &args[1]) else {
                unreachable!()
            };
            const EPS: f64 = 1.0e-6;
            let r = if (p1.x - p2.x).abs() <= EPS {
                f64::INFINITY
            } else if (p1.y - p2.y).abs() <= EPS {
                0.0
            } else {
                (p1.y - p2.y) / (p1.x - p2.x)
            };
            Ok(Value::Float(r))
        }
        "gcd" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("gcd"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            if let Some(v) = numeric_gcd_lcm(&args[0], &args[1], false) {
                return Ok(v);
            }
            fn to_i64(v: &Value<'_>) -> Result<i64, EvalError> {
                match v {
                    Value::Int(n) => Ok(*n as i64),
                    Value::BigInt(n) => Ok(*n),
                    other => Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "gcd/lcm need integer inputs, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                }
            }
            let mut a = to_i64(&args[0])?.unsigned_abs();
            let mut b = to_i64(&args[1])?.unsigned_abs();
            while b != 0 {
                let t = b;
                b = a % b;
                a = t;
            }
            // v7.39 (read01 int.c) — gcd(INT_MIN, 0) overflows the result
            // width (|INT_MIN| has no positive counterpart), PG's
            // "integer out of range" / "bigint out of range".
            let widest = matches!(&args[0], Value::BigInt(_)) || matches!(&args[1], Value::BigInt(_));
            if widest {
                if a > i64::MAX as u64 {
                    return Err(EvalError::TypeMismatch {
                        detail: "bigint out of range".into(),
                    });
                }
            } else if a > i32::MAX as u64 {
                return Err(EvalError::TypeMismatch {
                    detail: "integer out of range".into(),
                });
            }
            Ok(int_width_result(a as i64, &args[0], &args[1]))
        }
        "lcm" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("lcm"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            if let Some(v) = numeric_gcd_lcm(&args[0], &args[1], true) {
                return Ok(v);
            }
            fn to_i64(v: &Value<'_>) -> Result<i64, EvalError> {
                match v {
                    Value::Int(n) => Ok(*n as i64),
                    Value::BigInt(n) => Ok(*n),
                    other => Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "lcm() needs integer inputs, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                }
            }
            let a = to_i64(&args[0])?.unsigned_abs();
            let b = to_i64(&args[1])?.unsigned_abs();
            if a == 0 || b == 0 {
                return Ok(int_width_result(0, &args[0], &args[1]));
            }
            let mut x = a;
            let mut y = b;
            while y != 0 {
                let t = y;
                y = x % y;
                x = t;
            }
            let g = x;
            // v7.39 (read01 int.c) — overflow is an error, not saturation
            // (PG: lcm(2147483647, 2) -> "integer out of range").
            let widest =
                matches!(&args[0], Value::BigInt(_)) || matches!(&args[1], Value::BigInt(_));
            let cap = if widest { i64::MAX as u64 } else { i32::MAX as u64 };
            let lcm = (a / g).checked_mul(b).filter(|v| *v <= cap).ok_or_else(|| {
                EvalError::TypeMismatch {
                    detail: if widest {
                        "bigint out of range".into()
                    } else {
                        "integer out of range".into()
                    },
                }
            })?;
            Ok(int_width_result(lcm as i64, &args[0], &args[1]))
        }
        "radians" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("radians"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                v => {
                    let x = value_to_f64(v).ok_or_else(|| EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "radians() needs numeric, got {}",
                            crate::conversions::pg_type_name_for_error_opt(v.data_type())
                        ),
                    })?;
                    Ok(Value::Float(x * core::f64::consts::PI / 180.0))
                }
            }
        }
        "degrees" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("degrees"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                v => {
                    let x = value_to_f64(v).ok_or_else(|| EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "degrees() needs numeric, got {}",
                            crate::conversions::pg_type_name_for_error_opt(v.data_type())
                        ),
                    })?;
                    Ok(Value::Float(x * 180.0 / core::f64::consts::PI))
                }
            }
        }
        // v7.37.17 (17.6 siblings) — to_hex(int|bigint) — PG's
        // integer-to-hex-string conversion. Returns TEXT.
        "to_hex" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("to_hex"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Int(n) => Ok(Value::text(alloc::format!("{:x}", *n as u32))),
                Value::BigInt(n) => Ok(Value::text(alloc::format!("{:x}", *n as u64))),
                other => Err(EvalError::TypeMismatch {
                    detail: format!("to_hex() needs int/bigint, got {}", crate::conversions::pg_type_name_for_error_opt(other.data_type())),
                }),
            }
        }
        // v7.38 (read01 sweep) — PG 16 to_bin() / to_oct(): the binary /
        // octal string of an int4 / int8 (two's-complement width, matching
        // to_hex's `as u32` / `as u64`).
        "to_bin" | "to_oct" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let oct = name == "to_oct";
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Int(n) => Ok(Value::text(if oct {
                    alloc::format!("{:o}", *n as u32)
                } else {
                    alloc::format!("{:b}", *n as u32)
                })),
                Value::BigInt(n) => Ok(Value::text(if oct {
                    alloc::format!("{:o}", *n as u64)
                } else {
                    alloc::format!("{:b}", *n as u64)
                })),
                other => Err(EvalError::TypeMismatch {
                    detail: format!("{name}() needs int/bigint, got {}", crate::conversions::pg_type_name_for_error_opt(other.data_type())),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — pgcrypto gen_random_bytes(n)
        // returns n cryptographically-random bytes. SPG uses the
        // internal prng_next_u64() splitter (same underlying
        // pool used by random() and gen_random_uuid()) which is
        // seeded from wall-clock on Engine construction and is
        // fine for auth-token style usage. Real system-entropy
        // hardening queues with the crypto epic.
        // "random_bytes" is MySQL's spelling of gen_random_bytes.
        "gen_random_bytes" | "random_bytes" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let n = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::SmallInt(x) => i64::from(*x),
                Value::Int(x) => i64::from(*x),
                Value::BigInt(x) => *x,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "gen_random_bytes(): needs integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if n < 0 {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "gen_random_bytes(): {n} is negative"
                    ),
                });
            }
            // PG's gen_random_bytes caps at 1024 bytes. Match that.
            if n > 1024 {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "gen_random_bytes(): {n} exceeds cap of 1024 bytes"
                    ),
                });
            }
            let n = n as usize;
            let mut buf = alloc::vec::Vec::with_capacity(n);
            // v7.38 (read01 P5.24) — draw cryptographic bytes from the host
            // CSPRNG (server injects /dev/urandom). Only if none is attached
            // do we fall back to the non-cryptographic xorshift PRNG.
            if let Some(salt) = ctx.salt_fn {
                while buf.len() < n {
                    for b in salt() {
                        if buf.len() < n {
                            buf.push(b);
                        }
                    }
                }
            } else {
                while buf.len() < n {
                    let word = super::math::prng_next_u64();
                    for b in word.to_le_bytes() {
                        if buf.len() < n {
                            buf.push(b);
                        }
                    }
                }
            }
            Ok(Value::Bytes(buf.into()))
        }
        // pgcrypto gen_salt(algo [, iter]) returns a random salt
        // for the crypt() function. SPG doesn't yet ship crypt()
        // (bcrypt/blowfish support queues with the crypto epic);
        // return a stub-shape 22-char text so ORMs that call it
        // don't error at parse time.
        // gen_salt(type[, iter]) — random salt for crypt(). The
        // 'md5' scheme is real (matching the real md5crypt in
        // crypt() below); bf/des/xdes error honestly — their
        // ciphers (blowfish/DES) queue with the pgcrypto epic.
        "gen_salt" => {
            if args.is_empty() || args.len() > 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("gen_salt"), types: arg_type_list(args) });
            }
            let scheme = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.to_lowercase(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "gen_salt(): type must be text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            match scheme.as_str() {
                "md5" => {
                    const ITOA64: &[u8; 64] =
                        b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
                    let mut salt = alloc::string::String::from("$1$");
                    // v7.38 (read01 P5.24) — cryptographic salt from the host
                    // CSPRNG when available, PRNG only as a last resort.
                    let mut bits = if let Some(salt_fn) = ctx.salt_fn {
                        let s = salt_fn();
                        u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]])
                    } else {
                        super::math::prng_next_u64()
                    };
                    for _ in 0..8 {
                        salt.push(ITOA64[(bits & 63) as usize] as char);
                        bits >>= 6;
                    }
                    salt.push('$');
                    Ok(Value::text(salt))
                }
                "bf" | "des" | "xdes" => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "gen_salt('{scheme}'): scheme not yet supported — \
                         blowfish/DES ciphers queue with the pgcrypto epic; \
                         use gen_salt('md5')"
                    ),
                }),
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "gen_salt(): unknown salt type {other:?}"
                    ),
                }),
            }
        }
        // crypt(password, salt) — pgcrypto password hashing. The
        // '$1$' md5crypt scheme (FreeBSD algorithm) is real via
        // the md-5 crate; verifying is crypt(pw, stored) == stored,
        // exactly like PG. bcrypt/DES salts error honestly.
        "crypt" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("crypt"), types: arg_type_list(args) });
            }
            let (password, salt_full) = match (&args[0], &args[1]) {
                (Value::Null, _) | (_, Value::Null) => return Ok(Value::Null),
                (Value::Text(p), Value::Text(s)) => (p.as_bytes(), s.as_ref()),
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "crypt() takes 2 TEXT args".into(),
                    });
                }
            };
            let Some(rest) = salt_full.strip_prefix("$1$") else {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "crypt(): only the '$1$' md5crypt scheme is \
                         supported today (got {salt_full:?}); \
                         bcrypt/DES queue with the pgcrypto epic"
                    ),
                });
            };
            // Salt = up to 8 chars, terminated by '$' if present.
            let salt: &[u8] = rest
                .split('$')
                .next()
                .unwrap_or("")
                .as_bytes();
            let salt = &salt[..salt.len().min(8)];

            use md5::{Digest, Md5};
            // FreeBSD md5crypt.
            let mut ctx = Md5::new();
            ctx.update(password);
            ctx.update(b"$1$");
            ctx.update(salt);
            let mut alt = Md5::new();
            alt.update(password);
            alt.update(salt);
            alt.update(password);
            let alt_sum = alt.finalize();
            let mut plen = password.len();
            while plen > 0 {
                ctx.update(&alt_sum[..plen.min(16)]);
                plen = plen.saturating_sub(16);
            }
            let mut i = password.len();
            while i > 0 {
                if i & 1 != 0 {
                    ctx.update([0u8]);
                } else {
                    ctx.update(&password[..1]);
                }
                i >>= 1;
            }
            let mut current: [u8; 16] = ctx.finalize().into();
            for round in 0..1000 {
                let mut c = Md5::new();
                if round & 1 != 0 {
                    c.update(password);
                } else {
                    c.update(current);
                }
                if round % 3 != 0 {
                    c.update(salt);
                }
                if round % 7 != 0 {
                    c.update(password);
                }
                if round & 1 != 0 {
                    c.update(current);
                } else {
                    c.update(password);
                }
                current = c.finalize().into();
            }
            // Custom base64 of rearranged bytes.
            fn to64(out: &mut alloc::string::String, mut v: u32, n: usize) {
                const ITOA64: &[u8; 64] =
                    b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
                for _ in 0..n {
                    out.push(ITOA64[(v & 63) as usize] as char);
                    v >>= 6;
                }
            }
            let mut out = alloc::string::String::from("$1$");
            out.push_str(core::str::from_utf8(salt).unwrap_or(""));
            out.push('$');
            let c = &current;
            to64(
                &mut out,
                (u32::from(c[0]) << 16) | (u32::from(c[6]) << 8) | u32::from(c[12]),
                4,
            );
            to64(
                &mut out,
                (u32::from(c[1]) << 16) | (u32::from(c[7]) << 8) | u32::from(c[13]),
                4,
            );
            to64(
                &mut out,
                (u32::from(c[2]) << 16) | (u32::from(c[8]) << 8) | u32::from(c[14]),
                4,
            );
            to64(
                &mut out,
                (u32::from(c[3]) << 16) | (u32::from(c[9]) << 8) | u32::from(c[15]),
                4,
            );
            to64(
                &mut out,
                (u32::from(c[4]) << 16) | (u32::from(c[10]) << 8) | u32::from(c[5]),
                4,
            );
            to64(&mut out, u32::from(c[11]), 2);
            Ok(Value::text(out))
        }
        // v7.37.17 (17.6 siblings) — pgcrypto hmac(data, key, algo)
        // returns keyed-hash MAC. Uses RustCrypto's `hmac` crate
        // with the sha1/sha2 backends already in the dep graph.
        "hmac" => {
            if args.len() != 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("hmac"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let input: &[u8] = match &args[0] {
                Value::Text(s) => s.as_bytes(),
                Value::Bytes(b) => b.as_ref(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "hmac(): data must be text or bytea, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let key: &[u8] = match &args[1] {
                Value::Text(s) => s.as_bytes(),
                Value::Bytes(b) => b.as_ref(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "hmac(): key must be text or bytea, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let algo = match &args[2] {
                Value::Text(s) => s.to_ascii_lowercase(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "hmac(): type must be text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            use hmac::{Hmac, Mac};
            let out: alloc::vec::Vec<u8> = match algo.as_str() {
                "md5" => {
                    type H = Hmac<md5::Md5>;
                    let mut m = H::new_from_slice(key).map_err(|_| EvalError::TypeMismatch {
                        detail: "hmac(): invalid key length".into(),
                    })?;
                    m.update(input);
                    m.finalize().into_bytes().to_vec()
                }
                "sha1" => {
                    type H = Hmac<sha1::Sha1>;
                    let mut m = H::new_from_slice(key).map_err(|_| EvalError::TypeMismatch {
                        detail: "hmac(): invalid key length".into(),
                    })?;
                    m.update(input);
                    m.finalize().into_bytes().to_vec()
                }
                "sha224" => {
                    type H = Hmac<sha2::Sha224>;
                    let mut m = H::new_from_slice(key).map_err(|_| EvalError::TypeMismatch {
                        detail: "hmac(): invalid key length".into(),
                    })?;
                    m.update(input);
                    m.finalize().into_bytes().to_vec()
                }
                "sha256" => {
                    type H = Hmac<sha2::Sha256>;
                    let mut m = H::new_from_slice(key).map_err(|_| EvalError::TypeMismatch {
                        detail: "hmac(): invalid key length".into(),
                    })?;
                    m.update(input);
                    m.finalize().into_bytes().to_vec()
                }
                "sha384" => {
                    type H = Hmac<sha2::Sha384>;
                    let mut m = H::new_from_slice(key).map_err(|_| EvalError::TypeMismatch {
                        detail: "hmac(): invalid key length".into(),
                    })?;
                    m.update(input);
                    m.finalize().into_bytes().to_vec()
                }
                "sha512" => {
                    type H = Hmac<sha2::Sha512>;
                    let mut m = H::new_from_slice(key).map_err(|_| EvalError::TypeMismatch {
                        detail: "hmac(): invalid key length".into(),
                    })?;
                    m.update(input);
                    m.finalize().into_bytes().to_vec()
                }
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "hmac(): unsupported algorithm {other:?}; use md5/sha1/sha224/sha256/sha384/sha512"
                        ),
                    });
                }
            };
            Ok(Value::Bytes(out.into()))
        }
        // v7.37.17 (17.6 siblings) — pgcrypto digest(data, type)
        // returns the hash of data using the named algorithm. This
        // is PG's pgcrypto extension surface but many apps + ORMs
        // use it via the built-in sha functions we already ship.
        // Recognize the standard pgcrypto names.
        "digest" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("digest"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let input: &[u8] = match &args[0] {
                Value::Text(s) => s.as_bytes(),
                Value::Bytes(b) => b.as_ref(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "digest(): data must be text or bytea, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let algo = match &args[1] {
                Value::Text(s) => s.to_ascii_lowercase(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "digest(): type must be text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let out: alloc::vec::Vec<u8> = match algo.as_str() {
                "md5" => {
                    use md5::{Digest, Md5};
                    let mut h = Md5::new();
                    h.update(input);
                    h.finalize().to_vec()
                }
                "sha1" => {
                    use sha1::{Digest, Sha1};
                    let mut h = Sha1::new();
                    h.update(input);
                    h.finalize().to_vec()
                }
                "sha224" => {
                    use sha2::{Digest, Sha224};
                    let mut h = Sha224::new();
                    h.update(input);
                    h.finalize().to_vec()
                }
                "sha256" => {
                    use sha2::{Digest, Sha256};
                    let mut h = Sha256::new();
                    h.update(input);
                    h.finalize().to_vec()
                }
                "sha384" => {
                    use sha2::{Digest, Sha384};
                    let mut h = Sha384::new();
                    h.update(input);
                    h.finalize().to_vec()
                }
                "sha512" => {
                    use sha2::{Digest, Sha512};
                    let mut h = Sha512::new();
                    h.update(input);
                    h.finalize().to_vec()
                }
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "digest(): unsupported algorithm {other:?}; use md5/sha1/sha224/sha256/sha384/sha512"
                        ),
                    });
                }
            };
            Ok(Value::Bytes(out.into()))
        }
        // v7.37.17 (17.6 siblings) — PG's built-in md5(text|bytea)
        // returns the 32-char lowercase hex digest text (matches
        // PG default), NOT the raw bytes like sha256 does. This is
        // the historical PG spec: md5() is text-in / text-out.
        "md5" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("md5"), types: arg_type_list(args) });
            }
            use md5::{Digest, Md5};
            let input: &[u8] = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.as_bytes(),
                Value::Bytes(b) => b.as_ref(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "md5() needs text or bytea, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let mut h = Md5::new();
            h.update(input);
            let digest = h.finalize();
            // v7.39 (round 730) — nibble table, not write!(): the fmt
            // machinery cost more than the hash's own finalisation on
            // the 500k panel scan.
            const HEX: &[u8; 16] = b"0123456789abcdef";
            let mut hex = alloc::vec::Vec::with_capacity(32);
            for b in digest.iter() {
                hex.push(HEX[(b >> 4) as usize]);
                hex.push(HEX[(b & 0xf) as usize]);
            }
            Ok(Value::text(
                alloc::string::String::from_utf8(hex).expect("hex is ascii"),
            ))
        }
        // v7.37.17 (17.6 siblings) — MySQL TO_BASE64 / FROM_BASE64.
        // MySQL wraps the encoded form at 76 chars per line; the
        // decoder tolerates whitespace. FROM_BASE64 returns binary
        // (Bytes); invalid input → NULL, not an error.
        "to_base64" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("to_base64"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Text(_) | Value::Bytes(_) => {
                    let encoded = super::encoding::encode_text(&[
                        args[0].clone().into_owned(),
                        Value::text(alloc::string::String::from("base64")),
                    ])?;
                    let Value::Text(flat) = encoded else {
                        unreachable!("encode_text returns Text");
                    };
                    let mut wrapped = alloc::string::String::with_capacity(flat.len() + 8);
                    for (i, c) in flat.chars().enumerate() {
                        if i > 0 && i % 76 == 0 {
                            wrapped.push('\n');
                        }
                        wrapped.push(c);
                    }
                    Ok(Value::text(wrapped))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "to_base64() needs text or bytea, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        "from_base64" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("from_base64"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Text(s) => {
                    let compact: alloc::string::String =
                        s.chars().filter(|c| !c.is_whitespace()).collect();
                    match super::encoding::decode_text(&[
                        Value::text(compact),
                        Value::text(alloc::string::String::from("base64")),
                    ]) {
                        Ok(Value::Text(t)) => {
                            Ok(Value::Bytes(t.as_bytes().to_vec().into()))
                        }
                        Ok(other) => Ok(other),
                        // MySQL: invalid base64 → NULL.
                        Err(_) => Ok(Value::Null),
                    }
                }
                other => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "from_base64() needs text, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — MySQL SHA(str) (hex text — MySQL
        // semantics, unlike PG's bytes-returning sha1) and
        // SHA2(str, bits) with bits 0|224|256|384|512 (0 = 256).
        "sha" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("sha"), types: arg_type_list(args) });
            }
            use sha1::{Digest, Sha1};
            let input: &[u8] = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.as_bytes(),
                Value::Bytes(b) => b.as_ref(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "sha() needs text or bytea, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let mut h = Sha1::new();
            h.update(input);
            let mut hex = alloc::string::String::with_capacity(40);
            for b in h.finalize() {
                hex.push_str(&alloc::format!("{b:02x}"));
            }
            Ok(Value::text(hex))
        }
        "sha2" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("sha2"), types: arg_type_list(args) });
            }
            if args.iter().any(|a| matches!(a, Value::Null)) {
                return Ok(Value::Null);
            }
            use sha2::{Digest, Sha224, Sha256, Sha384, Sha512};
            let input: &[u8] = match &args[0] {
                Value::Text(s) => s.as_bytes(),
                Value::Bytes(b) => b.as_ref(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "sha2() needs text or bytea, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let bits = match &args[1] {
                Value::Int(n) => i64::from(*n),
                Value::SmallInt(n) => i64::from(*n),
                Value::BigInt(n) => *n,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "sha2() bits must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let digest: alloc::vec::Vec<u8> = match bits {
                0 | 256 => Sha256::digest(input).to_vec(),
                224 => Sha224::digest(input).to_vec(),
                384 => Sha384::digest(input).to_vec(),
                512 => Sha512::digest(input).to_vec(),
                // MySQL: unsupported bit length → NULL.
                _ => return Ok(Value::Null),
            };
            let mut hex = alloc::string::String::with_capacity(digest.len() * 2);
            for b in digest {
                hex.push_str(&alloc::format!("{b:02x}"));
            }
            Ok(Value::text(hex))
        }
        // MySQL LOAD_FILE: NULL without the FILE privilege /
        // secure_file_priv access — the shape unprivileged clients
        // always see. SPG does not expose host-filesystem reads
        // through SQL.
        "load_file" => Ok(Value::Null),
        // v7.37.17 (17.6 siblings) — PG cryptographic hash functions.
        // sha1 is already in the dep graph (users.rs MySQL auth);
        // sha2 provides sha224/sha256/sha384/sha512. v7.39 (round
        // 771 audit) — the sha* builtins return BYTEA exactly as
        // PG's do (measured `\xca97…|bytea`; the old note described
        // a hex-text shape).
        "sha1" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("sha1"), types: arg_type_list(args) });
            }
            use sha1::{Digest, Sha1};
            let digest = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => {
                    let mut h = Sha1::new();
                    h.update(s.as_bytes());
                    h.finalize().to_vec()
                }
                Value::Bytes(b) => {
                    let mut h = Sha1::new();
                    h.update(b.as_ref());
                    h.finalize().to_vec()
                }
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!("sha1() needs text or bytea, got {}", crate::conversions::pg_type_name_for_error_opt(other.data_type())),
                    });
                }
            };
            // v7.39 (round 415) — MySQL's SHA1 (and its SHA alias) return the
            // 40-char lowercase hex text (not bytes), so `SHA1(s) = 'abc…'`
            // compares directly. PG's own sha1() returns bytea; keep that.
            if ctx.mysql_dialect {
                let mut hex = alloc::string::String::with_capacity(40);
                for b in &digest {
                    use core::fmt::Write;
                    let _ = write!(hex, "{b:02x}");
                }
                Ok(Value::text(hex))
            } else {
                Ok(Value::Bytes(digest.into()))
            }
        }
        "sha224" | "sha256" | "sha384" | "sha512" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            use sha2::{Digest, Sha224, Sha256, Sha384, Sha512};
            let input: &[u8] = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.as_bytes(),
                Value::Bytes(b) => b.as_ref(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "{name}() needs text or bytea, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let out: alloc::vec::Vec<u8> = match name {
                "sha224" => {
                    let mut h = Sha224::new();
                    h.update(input);
                    h.finalize().to_vec()
                }
                "sha256" => {
                    let mut h = Sha256::new();
                    h.update(input);
                    h.finalize().to_vec()
                }
                "sha384" => {
                    let mut h = Sha384::new();
                    h.update(input);
                    h.finalize().to_vec()
                }
                "sha512" => {
                    let mut h = Sha512::new();
                    h.update(input);
                    h.finalize().to_vec()
                }
                _ => unreachable!(),
            };
            Ok(Value::Bytes(out.into()))
        }
        // v7.37.17 (17.6 siblings) — PG 14+ bit_count(x) counts
        // the 1-bits (popcount) in a bytea or integer input.
        "bit_count" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("bit_count"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::SmallInt(n) => Ok(Value::BigInt(
                    (*n).count_ones() as i64
                )),
                Value::Int(n) => Ok(Value::BigInt(n.count_ones() as i64)),
                Value::BigInt(n) => Ok(Value::BigInt(n.count_ones() as i64)),
                Value::Bytes(b) => {
                    let mut c: i64 = 0;
                    for byte in b.iter() {
                        c += byte.count_ones() as i64;
                    }
                    Ok(Value::BigInt(c))
                }
                // v7.38 (read01) — PG bit_count(bit)/bit_count(varbit): number of
                // set bits. The padding past nbits is canonically zero, so a
                // straight popcount over the packed bytes is exact.
                Value::BitString { bytes, .. } => {
                    let c: i64 = bytes.iter().map(|byte| i64::from(byte.count_ones())).sum();
                    Ok(Value::BigInt(c))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "bit_count() needs integer, bit or bytea, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — SQL:2003 BIT_LENGTH(x) is
        // OCTET_LENGTH(x) * 8. Uses the same input-type accepting
        // rules — TEXT (UTF-8 bytes) or BYTEA.
        "bit_length" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("bit_length"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.39 (round 521) — the padding does NOT count. This read
                // the stored bpchar form, so `bit_length('ab'::char(5))` was
                // 40 where PG gives 16. Measured: `length` and `bit_length`
                // both ignore a bpchar's trailing blanks and `octet_length`
                // does not, which is why only this arm changed.
                Value::BpChar(s) => {
                    let bytes = s.trim_end_matches(' ').len();
                    let bits = bytes.saturating_mul(8);
                    Ok(Value::Int(i32::try_from(bits).unwrap_or(i32::MAX)))
                }
                Value::Text(s) => {
                    let bytes = s.len();
                    let bits = bytes.saturating_mul(8);
                    let n = i32::try_from(bits).unwrap_or(i32::MAX);
                    Ok(Value::Int(n))
                }
                Value::Bytes(b) => {
                    let bytes = b.len();
                    let bits = bytes.saturating_mul(8);
                    let n = i32::try_from(bits).unwrap_or(i32::MAX);
                    Ok(Value::Int(n))
                }
                // PG bit_length(bit) is the bit count itself, not ×8.
                Value::BitString { nbits, .. } => {
                    Ok(Value::Int(i32::try_from(*nbits).unwrap_or(i32::MAX)))
                }
                // v7.39 (read01 char.c) — "char" is always one byte.
                Value::Char1(_) => Ok(Value::Int(8)),
                other => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "bit_length() needs text or bytea, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.11.6 — `array_length(arr, dim)` returns the element
        // count of `arr` along dimension `dim`. v7.11 only models
        // single-dimension arrays so dim must be 1 (otherwise NULL,
        // matching PG semantics for unsupported dimensions). NULL
        // array → NULL. v7.11 TEXT[] only; non-array operand is
        // a type mismatch.
        // v7.37.7 C.1.6 — `cardinality(arr)` is PG-standard for total
        // element count across all dimensions. SPG v7.11 models only
        // single-dim arrays, so the answer equals array_length(arr, 1)
        // for non-NULL arrays; NULL array → NULL. Routed here as a
        // synonym so dashboards / regression tools written against PG
        // just work.
        "cardinality" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("cardinality"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) {
                return Ok(Value::Null);
            }
            // v7.38 (read01, T10) — cardinality is the TOTAL element count
            // across all dimensions (2-D → rows × cols).
            if let Some((r, c)) = array_2d_dims(&args[0]) {
                return Ok(Value::Int(i32::try_from(r.saturating_mul(c)).unwrap_or(i32::MAX)));
            }
            let Some(len) = array_len(&args[0]) else {
                return Err(EvalError::TypeMismatch {
                    detail: format!(
                        "cardinality() arg must be an array, got {}",
                        crate::conversions::pg_type_name_for_error_opt(args[0].data_type())
                    ),
                });
            };
            let n = i32::try_from(len).unwrap_or(i32::MAX);
            Ok(Value::Int(n))
        }
        // PG `array_fill(value, dims [, lower_bounds])` — build an array of
        // `dims[0]` copies of `value`. SPG stores 1-D arrays; multi-dim fill
        // is an honest error. The optional lower-bounds arg is accepted and
        // ignored (SPG arrays are 1-based).
        "array_fill" => {
            if args.len() != 2 && args.len() != 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("array_fill"), types: arg_type_list(args) });
            }
            let dims: &[Option<i32>] = match &args[1] {
                Value::IntArray(d) => d,
                Value::Null => return Ok(Value::Null),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "array_fill(): dimensions must be int[], got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            // v7.39 (read01 arrayfuncs.c) — the 2-dimensional fill
            // (array_fill(v, ARRAY[r, c])) for the integer element types.
            if dims.len() == 2 {
                let r = dims[0].unwrap_or(0);
                let c = dims[1].unwrap_or(0);
                if r < 0 || c < 0 {
                    return Err(EvalError::TypeMismatch {
                        detail: "array_fill(): dimension must be non-negative".into(),
                    });
                }
                let (r, c) = (r as usize, c as usize);
                return match &args[0] {
                    Value::Int(x) => Ok(Value::IntArray2D(alloc::vec![alloc::vec![Some(*x); c]; r])),
                    Value::SmallInt(x) => Ok(Value::IntArray2D(
                        alloc::vec![alloc::vec![Some(i32::from(*x)); c]; r],
                    )),
                    Value::BigInt(x) => Ok(Value::BigIntArray2D(
                        alloc::vec![alloc::vec![Some(*x); c]; r],
                    )),
                    other => Err(EvalError::TypeMismatch {
                        detail: format!(
                            "array_fill(): unsupported 2-D element type {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                };
            }
            if dims.len() != 1 {
                return Err(EvalError::TypeMismatch {
                    detail: "array_fill(): only 1- and 2-dimensional fill are supported".into(),
                });
            }
            let n = dims[0].unwrap_or(0);
            if n < 0 {
                return Err(EvalError::TypeMismatch {
                    detail: "array_fill(): dimension must be non-negative".into(),
                });
            }
            let n = n as usize;
            match &args[0] {
                Value::Int(v) => Ok(Value::IntArray(alloc::vec![Some(*v); n])),
                Value::SmallInt(v) => Ok(Value::IntArray(alloc::vec![Some(i32::from(*v)); n])),
                Value::BigInt(v) => Ok(Value::BigIntArray(alloc::vec![Some(*v); n])),
                Value::Text(s) => Ok(Value::TextArray(alloc::vec![Some(s.to_string()); n])),
                other => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "array_fill(): unsupported element type {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        "array_length" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("array_length"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) || matches!(args[1], Value::Null) {
                return Ok(Value::Null);
            }
            let dim: i64 = match args[1] {
                Value::Int(n) => i64::from(n),
                Value::BigInt(n) => n,
                Value::SmallInt(n) => i64::from(n),
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "array_length() second arg must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(args[1].data_type())
                        ),
                    });
                }
            };
            // v7.38 (read01, T10) — 2-D: dim 1 → rows, dim 2 → cols.
            if let Some((r, c)) = array_2d_dims(&args[0]) {
                return Ok(match dim {
                    1 => Value::Int(i32::try_from(r).unwrap_or(i32::MAX)),
                    2 => Value::Int(i32::try_from(c).unwrap_or(i32::MAX)),
                    _ => Value::Null,
                });
            }
            let Some(len) = array_len(&args[0]) else {
                return Err(EvalError::TypeMismatch {
                    detail: format!(
                        "array_length() first arg must be an array, got {}",
                        crate::conversions::pg_type_name_for_error_opt(args[0].data_type())
                    ),
                });
            };
            // PG: an empty array has *no* dimensions, so
            // `array_length('{}'::int[], 1)` is NULL — not 0.
            if dim != 1 || len == 0 {
                return Ok(Value::Null);
            }
            let n = i32::try_from(len).unwrap_or(i32::MAX);
            Ok(Value::Int(n))
        }
        // v7.37.17 (17.6 siblings) — array_upper / array_lower /
        // array_ndims / array_dims. PG models multi-dim arrays with
        // per-dim lower/upper bounds; SPG v7.11 only models 1-D
        // arrays so:
        //   array_ndims(arr) → 1 if non-empty, NULL if empty
        //   array_lower(arr, 1) → 1 (PG default), NULL for other dims
        //   array_upper(arr, 1) → length, NULL for other dims
        //   array_dims(arr)  → '[1:N]' text or NULL for empty
        "array_upper" | "array_lower" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) || matches!(args[1], Value::Null) {
                return Ok(Value::Null);
            }
            let dim: i64 = match args[1] {
                Value::Int(n) => i64::from(n),
                Value::BigInt(n) => n,
                Value::SmallInt(n) => i64::from(n),
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "{name}() second arg must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(args[1].data_type())
                        ),
                    });
                }
            };
            // v7.38 (read01, T10) — 2-D: lower is 1 for dims 1 and 2; upper is
            // rows (dim 1) / cols (dim 2).
            if let Some((r, c)) = array_2d_dims(&args[0]) {
                return Ok(match (name, dim) {
                    ("array_lower", 1 | 2) => Value::Int(1),
                    ("array_upper", 1) => Value::Int(i32::try_from(r).unwrap_or(i32::MAX)),
                    ("array_upper", 2) => Value::Int(i32::try_from(c).unwrap_or(i32::MAX)),
                    _ => Value::Null,
                });
            }
            let Some(len) = array_len(&args[0]) else {
                return Err(EvalError::TypeMismatch {
                    detail: format!(
                        "{name}() first arg must be an array, got {}",
                        crate::conversions::pg_type_name_for_error_opt(args[0].data_type())
                    ),
                });
            };
            if dim != 1 || len == 0 {
                return Ok(Value::Null);
            }
            let result = if name == "array_lower" {
                1
            } else {
                i32::try_from(len).unwrap_or(i32::MAX)
            };
            Ok(Value::Int(result))
        }
        "array_ndims" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("array_ndims"), types: arg_type_list(args) });
            }
            if array_2d_dims(&args[0]).is_some() {
                return Ok(Value::Int(2));
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                other => match array_len(other) {
                    // PG: an empty array has no dimensions → NULL; a 1-D
                    // array → 1.
                    Some(0) => Ok(Value::Null),
                    Some(_) => Ok(Value::Int(1)),
                    None => Err(EvalError::TypeMismatch {
                        detail: format!(
                            "array_ndims() needs array, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                },
            }
        }
        "array_dims" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("array_dims"), types: arg_type_list(args) });
            }
            if matches!(&args[0], Value::Null) {
                return Ok(Value::Null);
            }
            // v7.38 (read01, T10) — 2-D → `[1:R][1:C]`.
            if let Some((r, c)) = array_2d_dims(&args[0]) {
                return Ok(Value::text(alloc::format!("[1:{r}][1:{c}]")));
            }
            let Some(len) = array_len(&args[0]) else {
                return Err(EvalError::TypeMismatch {
                    detail: format!(
                        "array_dims() needs array, got {}",
                        crate::conversions::pg_type_name_for_error_opt(args[0].data_type())
                    ),
                });
            };
            if len == 0 {
                Ok(Value::Null)
            } else {
                Ok(Value::text(alloc::format!("[1:{}]", len)))
            }
        }
        // v7.11.6 — `array_position(arr, val)` returns 1-based
        // index of the first element of `arr` equal to `val`, or
        // NULL if not found. PG NULL semantics: NULL array → NULL;
        // NULL val never matches (returns NULL if absent).
        "array_position" => {
            // v7.39 (round 257) — PG also has the three-argument form,
            // `array_position(arr, elem, start)`, which begins the scan at
            // subscript `start` (probed: a start past the end answers
            // NULL, and a NULL start is an error).
            if !(2..=3).contains(&args.len()) {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("array_position"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) {
                return Ok(Value::Null);
            }
            let start_at: usize = match args.get(2) {
                None => 0,
                Some(Value::Null) => {
                    return Err(EvalError::TypeMismatch {
                        detail: String::from("initial position must not be null"),
                    });
                }
                Some(v) => {
                    let n = match v {
                        Value::Int(n) => i64::from(*n),
                        Value::SmallInt(n) => i64::from(*n),
                        Value::BigInt(n) => *n,
                        other => {
                            return Err(EvalError::TypeMismatch {
                                detail: format!(
                                    "array_position() start must be an integer, got {}",
                                    crate::conversions::pg_type_name_for_error_opt(other.data_type())
                                ),
                            });
                        }
                    };
                    // Subscripts are 1-based; anything below 1 starts at the front.
                    usize::try_from(n.max(1) - 1).unwrap_or(usize::MAX)
                }
            };
            // PG refuses multidimensional search with its own text
            // (no good way to report a position).
            if matches!(
                args[0],
                Value::IntArray2D(_) | Value::BigIntArray2D(_) | Value::TextArray2D(_)
            ) {
                return Err(EvalError::TypeMismatch {
                    detail: String::from(
                        "searching for elements in multidimensional arrays is not supported",
                    ),
                });
            }
            let Some(len) = array_len(&args[0]) else {
                return Err(EvalError::TypeMismatch {
                    detail: format!(
                        "array_position() first arg must be an array, got {}",
                        crate::conversions::pg_type_name_for_error_opt(args[0].data_type())
                    ),
                });
            };
            // PG compares with IS NOT DISTINCT FROM semantics across every
            // element type (a NULL search value matches a NULL element:
            // `array_position(ARRAY[1,NULL,2], NULL)` → 2), reusing the
            // scalar `=` dispatch so cross-width numerics / date / uuid /
            // bytea / interval / money / jsonb all match consistently.
            for i in start_at..len {
                let elem = array_element_at(&args[0], i).unwrap_or(Value::Null);
                if array_search_match(&elem, &args[1])? {
                    return Ok(Value::Int(
                        i32::try_from(i).unwrap_or(i32::MAX) + array_lower_bound(&args[0]),
                    ));
                }
            }
            Ok(Value::Null)
        }
        // v7.39 (read01 utils/adt) — PG 17 array_reverse(arr): first
        // dimension reversed, lbound kept (SPG arrays are lbound-1).
        "array_reverse" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("array_reverse"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::IntArray(items) => {
                    let mut out = items.clone();
                    out.reverse();
                    Ok(Value::IntArray(out))
                }
                Value::BigIntArray(items) => {
                    let mut out = items.clone();
                    out.reverse();
                    Ok(Value::BigIntArray(out))
                }
                Value::SmallIntArray(items) => {
                    let mut out = items.clone();
                    out.reverse();
                    Ok(Value::SmallIntArray(out))
                }
                Value::FloatArray(items) => {
                    let mut out = items.clone();
                    out.reverse();
                    Ok(Value::FloatArray(out))
                }
                Value::BoolArray(items) => {
                    let mut out = items.clone();
                    out.reverse();
                    Ok(Value::BoolArray(out))
                }
                Value::TextArray(items) => {
                    let mut out = items.clone();
                    out.reverse();
                    Ok(Value::TextArray(out))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "array_reverse() needs array, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.39 (read01 utils/adt) — PG 17 array_sort(arr [,desc
        // [,nulls_first]]): first dimension, element default ordering;
        // NULLS default LAST asc / FIRST desc (PG sort convention).
        "array_sort" => {
            if args.is_empty() || args.len() > 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("array_sort"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) {
                return Ok(Value::Null);
            }
            let flag = |i: usize| -> Result<Option<bool>, EvalError> {
                match args.get(i) {
                    None => Ok(None),
                    Some(Value::Null) => Ok(None),
                    Some(Value::Bool(b)) => Ok(Some(*b)),
                    Some(other) => Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "array_sort() flag must be boolean, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                }
            };
            let descending = flag(1)?.unwrap_or(false);
            let nulls_first = flag(2)?.unwrap_or(descending);
            fn sort_opt<T: PartialOrd + Clone>(
                items: &[Option<T>],
                descending: bool,
                nulls_first: bool,
            ) -> alloc::vec::Vec<Option<T>> {
                let mut vals: alloc::vec::Vec<T> =
                    items.iter().filter_map(|v| v.clone()).collect();
                let nulls = items.len() - vals.len();
                vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
                if descending {
                    vals.reverse();
                }
                let mut out = alloc::vec::Vec::with_capacity(items.len());
                if nulls_first {
                    out.extend(core::iter::repeat_n(None, nulls));
                }
                out.extend(vals.into_iter().map(Some));
                if !nulls_first {
                    out.extend(core::iter::repeat_n(None, nulls));
                }
                out
            }
            match &args[0] {
                Value::IntArray(items) => {
                    Ok(Value::IntArray(sort_opt(items, descending, nulls_first)))
                }
                Value::BigIntArray(items) => {
                    Ok(Value::BigIntArray(sort_opt(items, descending, nulls_first)))
                }
                Value::SmallIntArray(items) => Ok(Value::SmallIntArray(sort_opt(
                    items,
                    descending,
                    nulls_first,
                ))),
                Value::FloatArray(items) => {
                    Ok(Value::FloatArray(sort_opt(items, descending, nulls_first)))
                }
                Value::BoolArray(items) => {
                    Ok(Value::BoolArray(sort_opt(items, descending, nulls_first)))
                }
                Value::TextArray(items) => {
                    Ok(Value::TextArray(sort_opt(items, descending, nulls_first)))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "array_sort() needs array, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — PG 16+ array_shuffle(arr)
        // returns a randomly-permuted copy. Fisher-Yates using the
        // internal prng_next_u64 splitter.
        "array_shuffle" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("array_shuffle"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::IntArray(items) => {
                    let mut out: alloc::vec::Vec<Option<i32>> = items.clone();
                    let n = out.len();
                    for i in (1..n).rev() {
                        let j = (super::math::prng_next_u64() as usize)
                            % (i + 1);
                        out.swap(i, j);
                    }
                    Ok(Value::IntArray(out))
                }
                Value::BigIntArray(items) => {
                    let mut out: alloc::vec::Vec<Option<i64>> = items.clone();
                    let n = out.len();
                    for i in (1..n).rev() {
                        let j = (super::math::prng_next_u64() as usize)
                            % (i + 1);
                        out.swap(i, j);
                    }
                    Ok(Value::BigIntArray(out))
                }
                Value::TextArray(items) => {
                    let mut out: alloc::vec::Vec<Option<alloc::string::String>> =
                        items.clone();
                    let n = out.len();
                    for i in (1..n).rev() {
                        let j = (super::math::prng_next_u64() as usize)
                            % (i + 1);
                        out.swap(i, j);
                    }
                    Ok(Value::TextArray(out))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "array_shuffle() needs array, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — PG 16+ array_sample(arr, n)
        // returns a random subset of n items from arr (partial
        // Fisher-Yates — pick n distinct indices).
        "array_sample" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("array_sample"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) {
                return Ok(Value::Null);
            }
            let n = match &args[1] {
                Value::Null => return Ok(Value::Null),
                Value::SmallInt(x) => i64::from(*x),
                Value::Int(x) => i64::from(*x),
                Value::BigInt(x) => *x,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "array_sample(): n must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if n < 0 {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "array_sample(): {n} is negative"
                    ),
                });
            }
            let n = n as usize;
            // PG: n outside 0..=len errors (22023), no clamping.
            if let Some(len) = array_len(&args[0])
                && n > len
            {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("sample size must be between 0 and {len}"),
                });
            }
            match &args[0] {
                Value::IntArray(items) => {
                    let take = n.min(items.len());
                    let mut src: alloc::vec::Vec<Option<i32>> = items.clone();
                    let src_n = src.len();
                    for i in 0..take {
                        let j = i + (super::math::prng_next_u64() as usize)
                            % (src_n - i);
                        src.swap(i, j);
                    }
                    Ok(Value::IntArray(src[..take].to_vec()))
                }
                Value::BigIntArray(items) => {
                    let take = n.min(items.len());
                    let mut src: alloc::vec::Vec<Option<i64>> = items.clone();
                    let src_n = src.len();
                    for i in 0..take {
                        let j = i + (super::math::prng_next_u64() as usize)
                            % (src_n - i);
                        src.swap(i, j);
                    }
                    Ok(Value::BigIntArray(src[..take].to_vec()))
                }
                Value::TextArray(items) => {
                    let take = n.min(items.len());
                    let mut src: alloc::vec::Vec<Option<alloc::string::String>> =
                        items.clone();
                    let src_n = src.len();
                    for i in 0..take {
                        let j = i + (super::math::prng_next_u64() as usize)
                            % (src_n - i);
                        src.swap(i, j);
                    }
                    Ok(Value::TextArray(src[..take].to_vec()))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "array_sample() needs array, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — array_remove(arr, val) returns
        // the array with every occurrence of val removed. NULL
        // passthrough on NULL array. NULL needle removes NULL items.
        // v7.39 (read01 round 72) — GENERIC over every element type. It used to
        // be written variant by variant, with arms for int arrays only, so
        // `array_remove(tags,'a')` failed — and its guard blamed the caller (see
        // round 71). `array_element_at` + `array_rebuild` make the element type
        // somebody else's problem, which is the only way this stays complete.
        "array_remove" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("array_remove"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) {
                return Ok(Value::Null);
            }
            let Some(len) = array_len(&args[0]) else {
                return Err(EvalError::TypeMismatch {
                    detail: format!(
                        "array_remove() first arg must be an array, got {}",
                        crate::conversions::pg_type_name_for_error_opt(args[0].data_type())
                    ),
                });
            };
            let mut kept: alloc::vec::Vec<Value<'static>> = alloc::vec::Vec::new();
            for i in 0..len {
                let elem = array_element_at(&args[0], i).unwrap_or(Value::Null);
                // PG matches with IS NOT DISTINCT FROM, so `array_remove(a, NULL)`
                // strips the NULLs.
                if !array_search_match(&elem, &args[1])? {
                    kept.push(elem);
                }
            }
            array_rebuild(&args[0], &kept).ok_or_else(|| EvalError::TypeMismatch {
                detail: format!(
                    "array_remove(): value of type {} does not fit the array's element type",
                    crate::conversions::pg_type_name_for_error_opt(args[1].data_type())
                ),
            })
        }
        // v7.37.17 (17.6 siblings) — array_replace(arr, from, to)
        // returns the array with every occurrence of `from` replaced
        // with `to`. NULL passthrough on NULL array. NULL from
        // replaces NULL items with to.
        "array_replace" => {
            if args.len() != 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("array_replace"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) {
                return Ok(Value::Null);
            }
            let Some(len) = array_len(&args[0]) else {
                return Err(EvalError::TypeMismatch {
                    detail: format!(
                        "array_replace() first arg must be an array, got {}",
                        crate::conversions::pg_type_name_for_error_opt(args[0].data_type())
                    ),
                });
            };
            let mut out: alloc::vec::Vec<Value<'static>> = alloc::vec::Vec::with_capacity(len);
            for i in 0..len {
                let elem = array_element_at(&args[0], i).unwrap_or(Value::Null);
                if array_search_match(&elem, &args[1])? {
                    out.push(args[2].clone().into_owned());
                } else {
                    out.push(elem);
                }
            }
            array_rebuild(&args[0], &out).ok_or_else(|| EvalError::TypeMismatch {
                detail: format!(
                    "array_replace(): value of type {} does not fit the array's element type",
                    crate::conversions::pg_type_name_for_error_opt(args[2].data_type())
                ),
            })
        }
        "array_positions" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("array_positions"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) {
                return Ok(Value::Null);
            }
            let Some(len) = array_len(&args[0]) else {
                return Err(EvalError::TypeMismatch {
                    detail: format!(
                        "array_positions() first arg must be an array, got {}",
                        crate::conversions::pg_type_name_for_error_opt(args[0].data_type())
                    ),
                });
            };
            // Same IS NOT DISTINCT FROM element match as array_position,
            // across every element type — a NULL search value collects the
            // positions of NULL elements (PG allows it here, unlike some
            // array functions).
            let mut hits: alloc::vec::Vec<Option<i32>> = alloc::vec::Vec::new();
            for i in 0..len {
                let elem = array_element_at(&args[0], i).unwrap_or(Value::Null);
                if array_search_match(&elem, &args[1])? {
                    hits.push(Some(
                        i32::try_from(i).unwrap_or(i32::MAX) + array_lower_bound(&args[0]),
                    ));
                }
            }
            Ok(Value::IntArray(hits))
        }
        // v7.37.17 (17.6 siblings) — array_append(arr, el) /
        // array_prepend(el, arr). PG semantics: a NULL array acts as
        // an empty array of the element's type (array_append(NULL, 3)
        // → {3}); a NULL element is appended as a NULL item. Both
        // NULL → NULL (PG can't resolve the polymorphic type either).
        // v7.37 D.53 — `UPDATE t SET arr[i] = v` desugars (in the parser) to
        // v7.39 (round 257) — `SET arr[lo:hi] = src`, desugared to
        // `arr = __array_assign_slice(arr, lo, hi, src)` (a NULL `hi` is
        // the open form `arr[lo:]`, which runs to the end). PG's rules,
        // all probed live: the slice is replaced in place; a source
        // shorter than the slice is an ERROR ("source array too small");
        // a longer one is truncated to the slice; a slice past the end
        // extends the array, NULL-padding the hole; and a NULL array
        // becomes a fresh array. Implemented as repeated single-element
        // assignment so every array variant's own logic is reused rather
        // than duplicated here.
        "__array_assign_slice" => {
            if args.len() != 4 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("__array_assign_slice"), types: arg_type_list(args) });
            }
            let bound = |v: &Value<'_>| -> Result<Option<i64>, EvalError> {
                match v {
                    Value::Null => Ok(None),
                    Value::SmallInt(n) => Ok(Some(i64::from(*n))),
                    Value::Int(n) => Ok(Some(i64::from(*n))),
                    Value::BigInt(n) => Ok(Some(*n)),
                    other => Err(EvalError::TypeMismatch {
                        detail: format!(
                            "array subscript must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                }
            };
            let lo = bound(&args[1])?.unwrap_or(1).max(1);
            let src = &args[3];
            let Some(src_len) = array_len(src) else {
                return Err(EvalError::TypeMismatch {
                    detail: format!(
                        "slice assignment needs an array source, got {}",
                        crate::conversions::pg_type_name_for_error_opt(src.data_type())
                    ),
                });
            };
            // An absent upper bound runs to the end of the SOURCE, which
            // is what PG's `arr[2:] = ARRAY[9,9]` does (probed: `{1,2,3}`
            // becomes `{1,9,9}`).
            let hi = match bound(&args[2])? {
                Some(h) => h,
                None => lo + i64::try_from(src_len).unwrap_or(0) - 1,
            };
            if hi < lo {
                return Ok(args[0].clone().into_owned());
            }
            let want = usize::try_from(hi - lo + 1).unwrap_or(0);
            if src_len < want {
                return Err(EvalError::TypeMismatch {
                    detail: String::from("source array too small"),
                });
            }
            let mut acc = args[0].clone().into_owned();
            for k in 0..want {
                let elem = array_element_at(src, k).unwrap_or(Value::Null);
                let idx = Value::BigInt(lo + i64::try_from(k).unwrap_or(0));
                acc = apply_function_dispatch("__array_assign", &[acc, idx, elem], ctx)?;
            }
            Ok(acc)
        }
        // `arr = __array_assign(arr, i, v)`. PG assigns to the i-th (1-based)
        // element, NULL-padding the array when i exceeds its current length.
        "__array_assign" => {
            if args.len() != 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("__array_assign"), types: arg_type_list(args) });
            }
            let idx: i64 = match &args[1] {
                Value::SmallInt(n) => i64::from(*n),
                Value::Int(n) => i64::from(*n),
                Value::BigInt(n) => *n,
                Value::Null => {
                    return Err(EvalError::TypeMismatch {
                        detail: "array subscript in an UPDATE must not be null".into(),
                    });
                }
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!("array subscript must be integer, got {}", crate::conversions::pg_type_name_for_error_opt(other.data_type())),
                    });
                }
            };
            if idx < 1 {
                return Err(EvalError::TypeMismatch {
                    detail: "array subscripts below 1 are not supported for assignment".into(),
                });
            }
            let pos = (idx - 1) as usize;
            let val = &args[2];
            let as_i32 = |v: &Value| -> Option<Option<i32>> {
                match v {
                    Value::Null => Some(None),
                    Value::Int(n) => Some(Some(*n)),
                    Value::SmallInt(n) => Some(Some(i32::from(*n))),
                    Value::BigInt(n) => i32::try_from(*n).ok().map(Some),
                    _ => None,
                }
            };
            let as_i64 = |v: &Value| -> Option<Option<i64>> {
                match v {
                    Value::Null => Some(None),
                    Value::Int(n) => Some(Some(i64::from(*n))),
                    Value::SmallInt(n) => Some(Some(i64::from(*n))),
                    Value::BigInt(n) => Some(Some(*n)),
                    _ => None,
                }
            };
            // A NULL array with an element assignment becomes a fresh array
            // padded up to the index (PG: `arr[3]=x` on NULL → `[NULL,NULL,x]`).
            match &args[0] {
                Value::TextArray(items) => {
                    let mut out = items.clone();
                    if pos >= out.len() {
                        out.resize(pos + 1, None);
                    }
                    out[pos] = match val {
                        Value::Null => None,
                        Value::Text(s) => Some(s.to_string()),
                        other => return Err(EvalError::TypeMismatch {
                            detail: format!("cannot assign {} to a text[] element", crate::conversions::pg_type_name_for_error_opt(other.data_type())),
                        }),
                    };
                    Ok(Value::TextArray(out))
                }
                Value::IntArray(items) => {
                    let mut out = items.clone();
                    if pos >= out.len() {
                        out.resize(pos + 1, None);
                    }
                    out[pos] = as_i32(val).ok_or_else(|| EvalError::TypeMismatch {
                        detail: format!("cannot assign {} to an int[] element", crate::conversions::pg_type_name_for_error_opt(val.data_type())),
                    })?;
                    Ok(Value::IntArray(out))
                }
                Value::BigIntArray(items) => {
                    let mut out = items.clone();
                    if pos >= out.len() {
                        out.resize(pos + 1, None);
                    }
                    out[pos] = as_i64(val).ok_or_else(|| EvalError::TypeMismatch {
                        detail: format!("cannot assign {} to a bigint[] element", crate::conversions::pg_type_name_for_error_opt(val.data_type())),
                    })?;
                    Ok(Value::BigIntArray(out))
                }
                Value::Null => {
                    // Infer the new array's type from the assigned value.
                    match val {
                        Value::Text(s) => {
                            let mut out = alloc::vec![None; pos + 1];
                            out[pos] = Some(s.to_string());
                            Ok(Value::TextArray(out))
                        }
                        Value::Int(_) | Value::SmallInt(_) => {
                            let mut out = alloc::vec![None; pos + 1];
                            out[pos] = as_i32(val).unwrap();
                            Ok(Value::IntArray(out))
                        }
                        Value::BigInt(_) => {
                            let mut out = alloc::vec![None; pos + 1];
                            out[pos] = as_i64(val).unwrap();
                            Ok(Value::BigIntArray(out))
                        }
                        Value::Null => Ok(Value::Null),
                        other => Err(EvalError::TypeMismatch {
                            detail: format!("cannot infer array type for element {}", crate::conversions::pg_type_name_for_error_opt(other.data_type())),
                        }),
                    }
                }
                other => Err(EvalError::TypeMismatch {
                    detail: format!("array element assignment target must be an array, got {}", crate::conversions::pg_type_name_for_error_opt(other.data_type())),
                }),
            }
        }
        "array_append" | "array_prepend" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            // Normalize to (array, element, prepend?).
            let (arr_v, el_v, prepend) = if name == "array_append" {
                (&args[0], &args[1], false)
            } else {
                (&args[1], &args[0], true)
            };
            let push_text = |items: &[Option<String>], el: Option<String>| {
                let mut out: alloc::vec::Vec<Option<String>> = items.to_vec();
                if prepend {
                    out.insert(0, el);
                } else {
                    out.push(el);
                }
                Value::TextArray(out)
            };
            let push_int = |items: &[Option<i32>], el: Option<i32>| {
                let mut out: alloc::vec::Vec<Option<i32>> = items.to_vec();
                if prepend {
                    out.insert(0, el);
                } else {
                    out.push(el);
                }
                Value::IntArray(out)
            };
            let push_bigint = |items: &[Option<i64>], el: Option<i64>| {
                let mut out: alloc::vec::Vec<Option<i64>> = items.to_vec();
                if prepend {
                    out.insert(0, el);
                } else {
                    out.push(el);
                }
                Value::BigIntArray(out)
            };
            let as_i32 = |v: &Value| -> Option<Option<i32>> {
                match v {
                    Value::Null => Some(None),
                    Value::Int(n) => Some(Some(*n)),
                    Value::SmallInt(n) => Some(Some(i32::from(*n))),
                    Value::BigInt(n) => i32::try_from(*n).ok().map(Some),
                    _ => None,
                }
            };
            let as_i64 = |v: &Value| -> Option<Option<i64>> {
                match v {
                    Value::Null => Some(None),
                    Value::Int(n) => Some(Some(i64::from(*n))),
                    Value::SmallInt(n) => Some(Some(i64::from(*n))),
                    Value::BigInt(n) => Some(Some(*n)),
                    _ => None,
                }
            };
            match arr_v {
                Value::Null => match el_v {
                    Value::Null => Ok(Value::Null),
                    Value::Text(s) => Ok(push_text(&[], Some(s.to_string()))),
                    Value::Int(_) | Value::SmallInt(_) => {
                        Ok(push_int(&[], as_i32(el_v).unwrap()))
                    }
                    Value::BigInt(n) => Ok(push_bigint(&[], Some(*n))),
                    other => Err(EvalError::TypeMismatch {
                        detail: format!(
                            "{name}(): unsupported element type {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                },
                Value::TextArray(items) => match el_v {
                    Value::Null => Ok(push_text(items, None)),
                    Value::Text(s) => Ok(push_text(items, Some(s.to_string()))),
                    other => Err(EvalError::TypeMismatch {
                        detail: format!(
                            "{name}(): element type {} doesn't match TextArray",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                },
                Value::IntArray(items) => match as_i32(el_v) {
                    Some(el) => Ok(push_int(items, el)),
                    None => Err(EvalError::TypeMismatch {
                        detail: format!(
                            "{name}(): element type {} doesn't match IntArray",
                            crate::conversions::pg_type_name_for_error_opt(el_v.data_type())
                        ),
                    }),
                },
                Value::BigIntArray(items) => match as_i64(el_v) {
                    Some(el) => Ok(push_bigint(items, el)),
                    None => Err(EvalError::TypeMismatch {
                        detail: format!(
                            "{name}(): element type {} doesn't match BigIntArray",
                            crate::conversions::pg_type_name_for_error_opt(el_v.data_type())
                        ),
                    }),
                },
                other => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "{name}() array arg must be an array, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — array_cat(arr1, arr2)
        // concatenates two arrays of the same element type. A NULL
        // side yields the other side unchanged (PG semantics).
        "array_cat" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("array_cat"), types: arg_type_list(args) });
            }
            match (&args[0], &args[1]) {
                (Value::Null, other) | (other, Value::Null) => {
                    Ok(other.clone().into_owned())
                }
                (Value::TextArray(a), Value::TextArray(b)) => {
                    let mut out = a.clone();
                    out.extend(b.iter().cloned());
                    Ok(Value::TextArray(out))
                }
                (Value::IntArray(a), Value::IntArray(b)) => {
                    let mut out = a.clone();
                    out.extend(b.iter().copied());
                    Ok(Value::IntArray(out))
                }
                (Value::BigIntArray(a), Value::BigIntArray(b)) => {
                    let mut out = a.clone();
                    out.extend(b.iter().copied());
                    Ok(Value::BigIntArray(out))
                }
                // v7.39 (read01 round 108) — 2-D matrices append their rows,
                // like PG (and like the `||` operator). Without these arms two
                // identically-typed matrices hit the catch-all and were
                // wrongly reported as differing element types.
                (Value::IntArray2D(a), Value::IntArray2D(b)) => {
                    let mut out = a.clone();
                    out.extend(b.iter().cloned());
                    Ok(Value::IntArray2D(out))
                }
                (Value::BigIntArray2D(a), Value::BigIntArray2D(b)) => {
                    let mut out = a.clone();
                    out.extend(b.iter().cloned());
                    Ok(Value::BigIntArray2D(out))
                }
                (Value::TextArray2D(a), Value::TextArray2D(b)) => {
                    let mut out = a.clone();
                    out.extend(b.iter().cloned());
                    Ok(Value::TextArray2D(out))
                }
                (Value::BoolArray2D(a), Value::BoolArray2D(b)) => {
                    let mut out = a.clone();
                    out.extend(b.iter().cloned());
                    Ok(Value::BoolArray2D(out))
                }
                (a, b) => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "array_cat() element types differ: {:?} vs {:?}",
                        a.data_type(),
                        b.data_type()
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — range constructor functions.
        // Until now ranges only entered SPG through '::int4range'
        // text casts; these are the PG constructor forms
        // int4range(lo, hi [, bounds]) etc. NULL bounds are
        // unbounded; equal bounds without '[]' inclusivity collapse
        // to the empty range (PG canonical). Element coercion
        // matches parse_range_element's shapes.
        "int4range" | "int8range" | "numrange" | "daterange" | "tsrange" | "tstzrange" => {
            if !matches!(args.len(), 2 | 3) {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            use spg_storage::RangeKind as K;
            let kind = match name {
                "int4range" => K::Int4,
                "int8range" => K::Int8,
                "numrange" => K::Num,
                "daterange" => K::Date,
                "tsrange" => K::Ts,
                _ => K::TsTz,
            };
            let (lower_inc, upper_inc) = match args.get(2) {
                None | Some(Value::Null) => (true, false),
                Some(Value::Text(b)) => match b.as_ref() {
                    "[)" => (true, false),
                    "[]" => (true, true),
                    "()" => (false, false),
                    "(]" => (false, true),
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: format!("invalid range bound flags: {other:?}"),
                        });
                    }
                },
                Some(other) => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "{name}() bounds must be text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let coerce = |v: &Value<'_>| -> Result<Option<Value<'static>>, EvalError> {
                Ok(match (kind, v) {
                    (_, Value::Null) => None,
                    (K::Int4, Value::Int(n)) => Some(Value::Int(*n)),
                    (K::Int4, Value::SmallInt(n)) => Some(Value::Int(i32::from(*n))),
                    (K::Int4, Value::BigInt(n)) => Some(Value::Int(
                        i32::try_from(*n).map_err(|_| EvalError::TypeMismatch {
                            detail: format!("{name}(): bound out of int4 range: {n}"),
                        })?,
                    )),
                    (K::Int8, Value::Int(n)) => Some(Value::BigInt(i64::from(*n))),
                    (K::Int8, Value::SmallInt(n)) => Some(Value::BigInt(i64::from(*n))),
                    (K::Int8, Value::BigInt(n)) => Some(Value::BigInt(*n)),
                    (K::Num, Value::Numeric { scaled, scale, .. }) => Some(Value::Numeric {
                        scaled: *scaled,
                        scale: *scale,
                     kind: spg_storage::NumericKind::Finite }),
                    (K::Num, Value::Int(n)) => Some(Value::Numeric {
                        scaled: i128::from(*n),
                        scale: 0,
                     kind: spg_storage::NumericKind::Finite }),
                    (K::Num, Value::SmallInt(n)) => Some(Value::Numeric {
                        scaled: i128::from(*n),
                        scale: 0,
                     kind: spg_storage::NumericKind::Finite }),
                    (K::Num, Value::BigInt(n)) => Some(Value::Numeric {
                        scaled: i128::from(*n),
                        scale: 0,
                     kind: spg_storage::NumericKind::Finite }),
                    // Float literals (numrange(1.1, 2.2)) route
                    // through the range-element text parse so the
                    // Numeric scale matches the lexeme.
                    (K::Num, Value::Float(f)) => Some(
                        crate::conversions::parse_range_element(
                            &alloc::format!("{f}"),
                            kind,
                        )
                        .ok_or_else(|| EvalError::TypeMismatch {
                            detail: format!("{name}(): cannot parse bound {f}"),
                        })?,
                    ),
                    (K::Date, Value::Date(d)) => Some(Value::Date(*d)),
                    (K::Ts | K::TsTz, Value::Timestamp(t)) => Some(Value::Timestamp(*t)),
                    (K::Ts | K::TsTz, Value::Date(d)) => {
                        Some(Value::Timestamp(crate::conversions::date_days_to_micros(*d)))
                    }
                    // Text bounds reuse the range-element parser.
                    (_, Value::Text(s)) => {
                        Some(crate::conversions::parse_range_element(s, kind).ok_or_else(
                            || EvalError::TypeMismatch {
                                detail: format!("{name}(): cannot parse bound {s:?}"),
                            },
                        )?)
                    }
                    (_, other) => {
                        return Err(EvalError::TypeMismatch {
                            detail: format!(
                                "{name}(): bound type {} doesn't match the range",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                })
            };
            let lower = coerce(&args[0])?;
            let upper = coerce(&args[1])?;
            // v7.39 (read01 rangetypes.c) — PG rejects misordered bounds
            // before canonicalization (int4range(5,1) errors, 22000).
            if crate::conversions::range_bounds_misordered(&lower, &upper) {
                return Err(EvalError::TypeMismatch {
                    detail: "range lower bound must be less than or equal to \
                             range upper bound"
                        .into(),
                });
            }
            // Canonicalize (infinite→exclusive + discrete `[)` fold) via the
            // shared helper so the constructors and the `'…'::int4range`
            // text-input path agree — `int4range(1,3,'[]')` is `[1,4)`.
            let (lower, upper, lower_inc, upper_inc, empty) =
                crate::conversions::canonicalize_range_bounds(
                    kind, lower, upper, lower_inc, upper_inc,
                )
                .ok_or_else(|| EvalError::TypeMismatch {
                    detail: format!("{name}(): range bound overflow while canonicalizing"),
                })?;
            if empty {
                return Ok(Value::Range {
                    kind,
                    lower: None,
                    upper: None,
                    lower_inc: false,
                    upper_inc: false,
                    empty: true,
                });
            }
            Ok(Value::Range {
                kind,
                lower: lower.map(alloc::boxed::Box::new),
                upper: upper.map(alloc::boxed::Box::new),
                lower_inc,
                upper_inc,
                empty: false,
            })
        }
        // v7.37.17 (17.6 siblings) — multirange constructor
        // functions: variadic over ranges of the matching kind.
        // Empty ranges are dropped; zero arguments produce the
        // empty multirange {}. No overlap coalescing — matches the
        // existing Multirange contract (the engine trusts the
        // caller, mirroring PG's _construct_array pattern).
        // v7.39 (round 256) — PG also has the polymorphic `multirange(range)`
        // spelling, which takes its kind from the argument.
        "int4multirange" | "int8multirange" | "nummultirange" | "datemultirange"
        | "tsmultirange" | "tstzmultirange" | "multirange" => {
            use spg_storage::RangeKind as K;
            let kind = match name {
                "int4multirange" => K::Int4,
                "int8multirange" => K::Int8,
                "nummultirange" => K::Num,
                "datemultirange" => K::Date,
                "tsmultirange" => K::Ts,
                "multirange" => match args.first() {
                    Some(Value::Range { kind, .. } | Value::Multirange { kind, .. }) => *kind,
                    _ => {
                        return Err(EvalError::TypeMismatch {
                            detail: String::from("multirange() takes exactly one range argument"),
                        });
                    }
                },
                _ => K::TsTz,
            };
            let mut ranges: alloc::vec::Vec<spg_storage::RangeSpan> = alloc::vec::Vec::new();
            for arg in args {
                match arg {
                    Value::Null => return Ok(Value::Null),
                    Value::Range {
                        kind: rk,
                        lower,
                        upper,
                        lower_inc,
                        upper_inc,
                        empty,
                    } => {
                        if *rk != kind {
                            return Err(EvalError::TypeMismatch {
                                detail: format!(
                                    "{name}(): range kind {rk:?} doesn't match {kind:?}"
                                ),
                            });
                        }
                        if *empty {
                            continue;
                        }
                        ranges.push(spg_storage::RangeSpan {
                            lower: lower.clone(),
                            upper: upper.clone(),
                            lower_inc: *lower_inc,
                            upper_inc: *upper_inc,
                            empty: false,
                        });
                    }
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: format!(
                                "{name}() arguments must be ranges, got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                }
            }
            // PG normalizes multirange members: sort + merge overlapping /
            // adjacent spans + drop empty, so overlapping inputs collapse
            // (`int4range(1,5),int4range(4,8)` → `{[1,8)}`).
            let ranges = super::binop::normalize_multirange_spans(kind, &ranges);
            Ok(Value::Multirange { kind, ranges })
        }
        // v7.37.17 (17.6 siblings) — generate_subscripts(arr, dim
        // [, reverse]) scalar surface: returns the valid subscripts
        // of the array's dim'th dimension as an IntArray (the parser
        // rewrites the FROM-clause SRF form into unnest over this).
        // SPG arrays are one-dimensional, so dim != 1 yields an
        // empty set — PG's behaviour for a missing dimension.
        "generate_subscripts" => {
            if !matches!(args.len(), 2 | 3) {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("generate_subscripts"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) || matches!(args[1], Value::Null) {
                return Ok(Value::Null);
            }
            let len = match &args[0] {
                Value::TextArray(items) => items.len(),
                Value::IntArray(items) => items.len(),
                Value::BigIntArray(items) => items.len(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "generate_subscripts() first arg must be an array, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let dim = match &args[1] {
                Value::Int(n) => i64::from(*n),
                Value::SmallInt(n) => i64::from(*n),
                Value::BigInt(n) => *n,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "generate_subscripts() dim must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let reverse = match args.get(2) {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(other) => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "generate_subscripts() reverse must be boolean, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let mut subs: alloc::vec::Vec<Option<i32>> = if dim == 1 {
                (1..=len as i32).map(Some).collect()
            } else {
                alloc::vec::Vec::new()
            };
            if reverse {
                subs.reverse();
            }
            Ok(Value::IntArray(subs))
        }
        // v7.37.17 (17.6 siblings) — PG 14+ trim_array(arr, n) removes
        // the last n elements. Errors like PG when n is negative or
        // exceeds the array length.
        "trim_array" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("trim_array"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) || matches!(args[1], Value::Null) {
                return Ok(Value::Null);
            }
            let n = match &args[1] {
                Value::Int(n) => i64::from(*n),
                Value::SmallInt(n) => i64::from(*n),
                Value::BigInt(n) => *n,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "trim_array() second arg must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let len = match &args[0] {
                Value::TextArray(items) => items.len(),
                Value::IntArray(items) => items.len(),
                Value::BigIntArray(items) => items.len(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "trim_array() first arg must be an array, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if n < 0 || n as usize > len {
                return Err(EvalError::TypeMismatch {
                    detail: format!(
                        "number of elements to trim must be between 0 and {len}"
                    ),
                });
            }
            let keep = len - n as usize;
            match &args[0] {
                Value::TextArray(items) => {
                    Ok(Value::TextArray(items[..keep].to_vec()))
                }
                Value::IntArray(items) => Ok(Value::IntArray(items[..keep].to_vec())),
                Value::BigIntArray(items) => {
                    Ok(Value::BigIntArray(items[..keep].to_vec()))
                }
                _ => unreachable!(),
            }
        }
        // v7.11.15 — `substring(s, start)` / `substring(s, start, length)`
        // for both TEXT and BYTEA. PG semantics: `start` is 1-based;
        // values ≤ 0 clamp into the string (i.e. effective start is
        // adjusted so the window still begins at index 1 — but
        // `length` is reduced by the clipped prefix). A NULL arg
        // makes the result NULL. Out-of-range windows return an
        // empty value, not NULL.
        // "mid" is the MySQL alias for 3-arg substring.
        "substring" | "substr" | "mid" => {
            if !matches!(args.len(), 2 | 3) {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            if args.iter().any(|a| matches!(a, Value::Null)) {
                return Ok(Value::Null);
            }
            // v7.37 D.24 — PG `substring(string FROM pattern)` /
            // `substring(string, pattern)`: when the 2nd arg is a TEXT pattern
            // (not an integer position), do POSIX regex extraction. A pattern
            // without a parenthesized subexpression → the whole match (== the
            // first regexp_substr match). A pattern WITH a capturing group → PG
            // returns the first group, which needs regex capture-group extraction
            // (a regex-engine gap, per Epic Rx P3) — honest-error rather than
            // silently returning the whole match.
            // v7.38 (read01, T7) — `substring(string FROM pattern)` returns the
            // first capturing group when the pattern has one (else the whole
            // match), matching PG. NULL args pass through as NULL.
            // v7.39 (round 468) — the regex reading belongs to PG's
            // `substring(string, pattern)` ALONE. `substr` has no such
            // overload there (PG coerces the literal and answers `bcdef`
            // for `substr('abcdef','2')`), and MySQL has no regex form at
            // all — MariaDB answers `bcdef` for `SUBSTRING('abcdef','2')`
            // and the empty string for `SUBSTRING('abcdef','bc')`. Both
            // measured; both used to reach the pattern matcher and answer
            // NULL or a match.
            if name == "substring"
                && !ctx.mysql_dialect
                && args.len() == 2
                && matches!(&args[1], Value::Text(_))
            {
                let (Value::Text(src), Value::Text(pat)) = (&args[0], &args[1]) else {
                    return Ok(Value::Null);
                };
                return super::regexp::substring_pattern(src, pat);
            }
            // v7.38 (read01, T17) — SQL-standard `substring(text FROM sql_regex
            // FOR escape)`: SIMILAR-TO pattern with `<esc>"..."<esc>"` (`#"..#"`)
            // delimiting the returned portion. Convert to a POSIX regex where the
            // markers become a capturing group, then reuse the group-extracting
            // POSIX substring. Only fires when both arg1 and arg2 are TEXT so a
            // real numeric `FOR len` still takes the positional path below.
            if name == "substring"
                && !ctx.mysql_dialect
                && args.len() == 3
                && matches!(&args[1], Value::Text(_))
                && matches!(&args[2], Value::Text(_))
            {
                let (Value::Text(src), Value::Text(pat), Value::Text(esc)) =
                    (&args[0], &args[1], &args[2])
                else {
                    return Ok(Value::Null);
                };
                let esc_ch = esc.chars().next();
                let posix = similar_substring_to_posix(pat, esc_ch);
                return super::regexp::substring_pattern(src, &posix);
            }
            let start: i64 = substring_position_arg(&args[1], ctx.mysql_dialect, "start")?;
            let length: Option<i64> = if args.len() == 3 {
                Some(substring_position_arg(
                    &args[2],
                    ctx.mysql_dialect,
                    "length",
                )?)
            } else {
                None
            };
            // v7.39 (round 376) — MySQL indexes a negative start from the
            // END (`SUBSTRING('abcdef', -2)` is 'ef'), and returns the
            // empty string for start 0, an out-of-range negative start, or
            // a negative length — where PG clamps the start to 1 and raises
            // on a negative length (measured on MariaDB 11).
            let start = if ctx.mysql_dialect {
                let empty = || match &args[0] {
                    Value::Bytes(_) => Value::bytes(Vec::new()),
                    _ => Value::text(String::new()),
                };
                if start == 0 || length.is_some_and(|l| l < 0) {
                    return Ok(empty());
                }
                if start < 0 {
                    let content_len: i64 = match &args[0] {
                        Value::Text(s) => s.chars().count() as i64,
                        Value::Bytes(b) => b.len() as i64,
                        _ => 0,
                    };
                    let shifted = content_len + start + 1;
                    if shifted < 1 {
                        return Ok(empty());
                    }
                    shifted
                } else {
                    start
                }
            } else {
                start
            };
            // PG: when length is given, end = start + length; if
            // end < start the result is empty. Clip start to 1.
            let (effective_start, effective_length): (i64, Option<i64>) = match length {
                Some(len) => {
                    // PG raises on a negative length; a non-negative length
                    // whose window ends at or before position 1 is empty.
                    if len < 0 {
                        return Err(EvalError::TypeMismatch {
                            detail: "negative substring length not allowed".into(),
                        });
                    }
                    let end = start.saturating_add(len);
                    if end <= 1 {
                        return Ok(match &args[0] {
                            Value::Text(_) => Value::text(String::new()),
                            Value::Bytes(_) => Value::bytes(Vec::new()),
                            Value::BitString { .. } => {
                                Value::BitString { nbits: 0, bytes: alloc::borrow::Cow::Owned(Vec::new()) }
                            }
                            _ => {
                                return Err(substring_no_overload(args));
                            }
                        });
                    }
                    let eff_start = start.max(1);
                    let eff_len = end - eff_start;
                    (eff_start, Some(eff_len.max(0)))
                }
                None => (start.max(1), None),
            };
            match &args[0] {
                Value::Text(s) => {
                    // PG counts in characters (codepoints) for TEXT.
                    // v7.39 (round 610) — walked as byte offsets rather than
                    // collected into a `Vec<char>` and re-collected out of it:
                    // that vector cost four bytes a character of the WHOLE
                    // input to hand back a slice of it.
                    let skip = (effective_start - 1) as usize;
                    let mut byte_start: Option<usize> = None;
                    let mut byte_end = s.len();
                    let stop = effective_length.map(|n| skip.saturating_add(n as usize));
                    for (nth, (byte, _)) in s.char_indices().enumerate() {
                        if nth == skip {
                            byte_start = Some(byte);
                        }
                        if Some(nth) == stop {
                            byte_end = byte;
                            break;
                        }
                    }
                    let Some(byte_start) = byte_start else {
                        return Ok(Value::text(String::new()));
                    };
                    if byte_start >= byte_end {
                        return Ok(Value::text(String::new()));
                    }
                    Ok(Value::text(alloc::string::String::from(
                        &s[byte_start..byte_end],
                    )))
                }
                Value::Bytes(b) => {
                    let skip = (effective_start - 1) as usize;
                    if skip >= b.len() {
                        return Ok(Value::bytes(Vec::new()));
                    }
                    let take = match effective_length {
                        Some(n) => (n as usize).min(b.len() - skip),
                        None => b.len() - skip,
                    };
                    Ok(Value::bytes(b[skip..skip + take].to_vec()))
                }
                // PG substring(bit/varbit FROM s FOR l) — bit-level slice
                // (MSB-first, 1-based), repacked into a new bit string.
                Value::BitString { nbits, bytes } => {
                    let skip = (effective_start - 1) as usize;
                    let total = *nbits as usize;
                    if skip >= total {
                        return Ok(Value::BitString {
                            nbits: 0,
                            bytes: alloc::borrow::Cow::Owned(Vec::new()),
                        });
                    }
                    let take = match effective_length {
                        Some(n) => (n as usize).min(total - skip),
                        None => total - skip,
                    };
                    let bit_at = |i: usize| -> u8 { (bytes[i / 8] >> (7 - i % 8)) & 1 };
                    let mut out = alloc::vec![0u8; take.div_ceil(8)];
                    for j in 0..take {
                        if bit_at(skip + j) == 1 {
                            out[j / 8] |= 1u8 << (7 - j % 8);
                        }
                    }
                    Ok(Value::BitString {
                        nbits: u32::try_from(take).unwrap_or(u32::MAX),
                        bytes: alloc::borrow::Cow::Owned(out),
                    })
                }
                _ => Err(substring_no_overload(args)),
            }
        }
        // v7.11.15 — `position(needle, haystack)`. PG semantics:
        // 1-based byte/char index of first occurrence, or 0 if
        // absent. NULL on either operand → NULL. Empty needle
        // returns 1 (PG convention). Works on TEXT (char positions)
        // and BYTEA (byte positions). (The PG-spec syntax `position(
        // needle IN haystack)` is not parsed in v7.11; clients must
        // call the function-call form.)
        "position" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("position"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) || matches!(args[1], Value::Null) {
                return Ok(Value::Null);
            }
            match (&args[0], &args[1]) {
                (Value::Text(needle), Value::Text(haystack)) => {
                    if needle.is_empty() {
                        return Ok(Value::Int(1));
                    }
                    // Char-based position (PG uses character count).
                    let h_chars: Vec<char> = haystack.chars().collect();
                    let n_chars: Vec<char> = needle.chars().collect();
                    if n_chars.len() > h_chars.len() {
                        return Ok(Value::Int(0));
                    }
                    for i in 0..=h_chars.len() - n_chars.len() {
                        if h_chars[i..i + n_chars.len()] == n_chars[..] {
                            return Ok(Value::Int(i32::try_from(i + 1).unwrap_or(i32::MAX)));
                        }
                    }
                    Ok(Value::Int(0))
                }
                (Value::Bytes(needle), Value::Bytes(haystack)) => {
                    if needle.is_empty() {
                        return Ok(Value::Int(1));
                    }
                    if needle.len() > haystack.len() {
                        return Ok(Value::Int(0));
                    }
                    for i in 0..=haystack.len() - needle.len() {
                        if &haystack[i..i + needle.len()] == needle.as_ref() {
                            return Ok(Value::Int(i32::try_from(i + 1).unwrap_or(i32::MAX)));
                        }
                    }
                    Ok(Value::Int(0))
                }
                (a, b) => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "position() operands must both be text or both bytea, got {:?} and {:?}",
                        a.data_type(),
                        b.data_type()
                    ),
                }),
            }
        }
        // MySQL hex(int|text) — uppercase hex of an integer's value
        // or of a string's bytes.
        "hex" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("hex"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Int(n) => {
                    Ok(Value::text(alloc::format!("{:X}", *n as i64 as u64)))
                }
                Value::SmallInt(n) => {
                    Ok(Value::text(alloc::format!("{:X}", *n as i64 as u64)))
                }
                Value::BigInt(n) => {
                    Ok(Value::text(alloc::format!("{:X}", *n as u64)))
                }
                Value::Text(s) => {
                    let mut out = alloc::string::String::with_capacity(s.len() * 2);
                    for b in s.as_bytes() {
                        out.push_str(&alloc::format!("{b:02X}"));
                    }
                    Ok(Value::text(out))
                }
                Value::Bytes(b) => {
                    let mut out = alloc::string::String::with_capacity(b.len() * 2);
                    for byte in b.iter() {
                        out.push_str(&alloc::format!("{byte:02X}"));
                    }
                    Ok(Value::text(out))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "hex() needs int/text/bytea, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // MySQL unhex(hex_text) — hex string back to bytes; NULL on
        // invalid input (MySQL semantics, not an error).
        "unhex" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("unhex"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Text(s) => {
                    let t = s.as_ref();
                    if t.len() % 2 != 0 {
                        return Ok(Value::Null);
                    }
                    let mut out = alloc::vec::Vec::with_capacity(t.len() / 2);
                    let bytes = t.as_bytes();
                    for pair in bytes.chunks(2) {
                        let hi = (pair[0] as char).to_digit(16);
                        let lo = (pair[1] as char).to_digit(16);
                        match (hi, lo) {
                            (Some(h), Some(l)) => out.push((h * 16 + l) as u8),
                            _ => return Ok(Value::Null),
                        }
                    }
                    Ok(Value::Bytes(alloc::borrow::Cow::Owned(out)))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "unhex() needs text, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // MySQL conv(n, from_base, to_base) — base conversion
        // (2-36). Negative to_base renders as signed.
        "conv" => {
            if args.len() != 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("conv"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let digits = match &args[0] {
                Value::Text(s) => s.as_ref().to_string(),
                Value::Int(n) => n.to_string(),
                Value::BigInt(n) => n.to_string(),
                Value::SmallInt(n) => n.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "conv() needs text/int, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let base_of = |v: &Value<'_>| -> Option<i64> {
                match v {
                    Value::Int(n) => Some(i64::from(*n)),
                    Value::BigInt(n) => Some(*n),
                    Value::SmallInt(n) => Some(i64::from(*n)),
                    _ => None,
                }
            };
            let (Some(from_base), Some(to_base)) =
                (base_of(&args[1]), base_of(&args[2]))
            else {
                return Err(EvalError::TypeMismatch {
                    detail: "conv() bases must be integers".into(),
                });
            };
            if !(2..=36).contains(&from_base.abs())
                || !(2..=36).contains(&to_base.abs())
            {
                return Ok(Value::Null);
            }
            let trimmed = digits.trim();
            let (neg, body) = match trimmed.strip_prefix('-') {
                Some(rest) => (true, rest),
                None => (false, trimmed),
            };
            let Ok(mag) = u64::from_str_radix(body, from_base.unsigned_abs() as u32)
            else {
                return Ok(Value::text::<String>("0".into()));
            };
            // MySQL treats values as unsigned unless to_base < 0.
            let value: u64 = if neg { (mag as i64).wrapping_neg() as u64 } else { mag };
            fn to_base_str(mut v: u64, base: u64) -> alloc::string::String {
                const DIGITS: &[u8; 36] =
                    b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
                if v == 0 {
                    return "0".into();
                }
                let mut out = alloc::vec::Vec::new();
                while v > 0 {
                    out.push(DIGITS[(v % base) as usize]);
                    v /= base;
                }
                out.reverse();
                alloc::string::String::from_utf8(out).unwrap_or_default()
            }
            let rendered = if to_base < 0 {
                let signed = value as i64;
                if signed < 0 {
                    alloc::format!(
                        "-{}",
                        to_base_str(signed.unsigned_abs(), to_base.unsigned_abs())
                    )
                } else {
                    to_base_str(signed as u64, to_base.unsigned_abs())
                }
            } else {
                to_base_str(value, to_base as u64)
            };
            Ok(Value::text(rendered))
        }
        // MySQL bin(n) / oct(n) — binary / octal digit strings.
        "bin" | "oct" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let n = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Int(n) => i64::from(*n),
                Value::BigInt(n) => *n,
                Value::SmallInt(n) => i64::from(*n),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "{name}() needs integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let rendered = if name == "bin" {
                alloc::format!("{:b}", n as u64)
            } else {
                alloc::format!("{:o}", n as u64)
            };
            Ok(Value::text(rendered))
        }
        // MySQL ord(s) — the code of the first character: for
        // multi-byte chars, its UTF-8 bytes read as a big-endian
        // number (matches MySQL's utf8mb4 behavior).
        // v7.39 (round 377) — MySQL introspection: CHARSET(x) / COLLATION(x)
        // report the argument's character set / collation. SPG stores text
        // as UTF-8 with the folding default collation, so a text-typed
        // argument is `utf8mb4` / `utf8mb4_uca1400_ai_ci`; a number or a
        // binary string is `binary` / `binary` (measured on MariaDB 11).
        // PG has no such functions, so this only resolves under the dialect.
        "charset" | "collation" if ctx.mysql_dialect => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let is_text = matches!(
                &args[0],
                Value::Text(_) | Value::Json(_) | Value::BpChar(_)
            );
            let out = if name == "charset" {
                if is_text { "utf8mb4" } else { "binary" }
            } else if is_text {
                // v7.40.0 — the SESSION's collation, which is MySQL
                // 9.7.2's `utf8mb4_0900_ai_ci`. This was hard-coded to
                // `utf8mb4_uca1400_ai_ci`, which is MARIADB's default:
                // SPG reports itself as MySQL and answered a name MySQL
                // does not have. Measured against 9.7.2, which answers
                // its own default here and in `@@collation_connection`
                // — one value, from one place.
                crate::collate::MYSQL_DEFAULT_CONNECTION_COLLATION
            } else {
                "binary"
            };
            Ok(Value::text(out))
        }
        "ord" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("ord"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Text(s) => {
                    let mut value: i64 = 0;
                    match s.chars().next() {
                        None => Ok(Value::BigInt(0)),
                        Some(c) => {
                            let mut buf = [0u8; 4];
                            for b in c.encode_utf8(&mut buf).as_bytes() {
                                value = (value << 8) | i64::from(*b);
                            }
                            Ok(Value::BigInt(value))
                        }
                    }
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "ord() needs text, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // MySQL lcase / ucase — aliases of lower / upper.
        "upper" | "ucase" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Text(s) => Ok(Value::text(s.to_uppercase())),
                // PG `upper(anyrange)` returns the upper bound (NULL for an
                // empty or upper-unbounded range).
                Value::Range { upper, empty, .. } => Ok(if *empty {
                    Value::Null
                } else {
                    upper.as_ref().map_or(Value::Null, |v| (**v).clone())
                }),
                // v7.39 (read01 multirangetypes.c) — upper(anymultirange):
                // the last span's upper bound.
                Value::Multirange { ranges, .. } => Ok(ranges
                    .last()
                    .and_then(|s| s.upper.as_ref())
                    .map_or(Value::Null, |v| (**v).clone())),
                // v7.40.11 — MySQL's UPPER takes any type and renders it
                // first: measured on 9.7.2, `UPPER(123)` is `123`,
                // `LOWER(45.6)` is `45.6`, `UPPER(TRUE)` is `1`.
                // PostgreSQL 18.6 refuses the same call
                // (`function upper(integer) does not exist`), so the
                // coercion is dialect-gated rather than universal.
                //
                // Found by running Connector/J's own
                // `DatabaseMetaData.getColumns` query, which wraps
                // `UPPER(...)` around a CASE whose arms are numeric
                // (`NUMERIC_SCALE`, column sizes): every JDBC caller
                // that reflects a table hit `upper() needs text, got
                // bigint` and got no columns back.
                other if ctx.mysql_dialect => Ok(Value::text(
                    super::strings::value_to_format_text_styled_ref(other, &ctx.render_style)
                        .to_uppercase(),
                )),
                other => Err(EvalError::TypeMismatch {
                    detail: format!("upper() needs text, got {}", crate::conversions::pg_type_name_for_error_opt(other.data_type())),
                }),
            }
        }
        "lower" | "lcase" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.39 (round 521) — per CHARACTER, because
                // `str::to_lowercase` applies Greek's final-sigma rule and
                // PG's `lower` does not: measured, `lower('ΣΟΦΟΣ')` is
                // `σοφοσ` there and this answered `σοφος`. Same reason
                // `casefold` stopped using it.
                Value::Text(s) => Ok(Value::text(
                    s.chars()
                        .flat_map(char::to_lowercase)
                        .collect::<alloc::string::String>(),
                )),
                // PG `lower(anyrange)` returns the lower bound (NULL for an
                // empty or lower-unbounded range).
                Value::Range { lower, empty, .. } => Ok(if *empty {
                    Value::Null
                } else {
                    lower.as_ref().map_or(Value::Null, |v| (**v).clone())
                }),
                // v7.39 (read01 multirangetypes.c) — lower(anymultirange):
                // the first span's lower bound (canonical order).
                Value::Multirange { ranges, .. } => Ok(ranges
                    .first()
                    .and_then(|s| s.lower.as_ref())
                    .map_or(Value::Null, |v| (**v).clone())),
                // See `upper` above — same measurement, same dialect gate.
                other if ctx.mysql_dialect => Ok(Value::text(
                    super::strings::value_to_format_text_styled_ref(other, &ctx.render_style)
                        .chars()
                        .flat_map(char::to_lowercase)
                        .collect::<alloc::string::String>(),
                )),
                other => Err(EvalError::TypeMismatch {
                    detail: format!("lower() needs text, got {}", crate::conversions::pg_type_name_for_error_opt(other.data_type())),
                }),
            }
        }
        "abs" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("abs"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.38 (read01 P4.18) — abs(INT_MIN) has no representable
                // result; error like PG ("out of range") instead of wrapping
                // back to the negative INT_MIN.
                // v7.39 (read01 round 107) — abs(smallint) / abs(real) were
                // missing; PG has both. checked_abs on i16::MIN errors like PG
                // ("smallint out of range").
                Value::SmallInt(n) => n.checked_abs().map(Value::SmallInt).ok_or_else(|| {
                    EvalError::TypeMismatch {
                        detail: "smallint out of range".into(),
                    }
                }),
                Value::Int(n) => n.checked_abs().map(Value::Int).ok_or_else(|| {
                    EvalError::TypeMismatch {
                        detail: "integer out of range".into(),
                    }
                }),
                Value::BigInt(n) => n.checked_abs().map(Value::BigInt).ok_or_else(|| {
                    EvalError::TypeMismatch {
                        detail: "bigint out of range".into(),
                    }
                }),
                Value::Float(x) => Ok(Value::Float(x.abs())),
                Value::Real(x) => Ok(Value::Real(x.abs())),
                // PG `abs(numeric)` returns numeric — preserve the type
                // and scale, negating only the sign of the mantissa.
                Value::Numeric { scaled, scale, .. } => Ok(Value::Numeric {
                    scaled: scaled.abs(),
                    scale: *scale,
                 kind: spg_storage::NumericKind::Finite }),
                other => Err(EvalError::TypeMismatch {
                    detail: format!("abs() needs numeric, got {}", crate::conversions::pg_type_name_for_error_opt(other.data_type())),
                }),
            }
        }
        "coalesce" => {
            let result = args
                .iter()
                .find(|a| !matches!(a, Value::Null))
                .map(|a| a.clone().into_owned())
                .unwrap_or(Value::Null);
            // v7.38 (read01) — widen to the PG common type of all branches so
            // `COALESCE(1, 2.5)` is numeric, not integer. (A typed NULL branch
            // — `COALESCE(1, NULL::bigint)` — carries no runtime type here, so
            // that widening is handled statically elsewhere, not from values.)
            let types: alloc::vec::Vec<spg_storage::DataType> =
                args.iter().filter_map(Value::data_type).collect();
            Ok(super::widen_to_common(result, &types))
        }
        "date_trunc" => date_trunc(args, ctx),
        // v7.37.17 (17.6 siblings) — PG 14+ date_bin(stride, ts, origin)
        // "bins" ts to the nearest lower multiple of stride from
        // origin. Real implementation: compute integer micros
        // between ts and origin, divide by stride, multiply back,
        // add to origin.
        "date_bin" => {
            if args.len() != 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("date_bin"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            // stride: Interval (months=0 or reject — PG rejects
            // month-strides because months aren't a fixed length).
            // PG coerces an unadorned interval string ('15 minutes') to
            // interval for the stride argument, so accept both a real
            // Interval value and a Text literal.
            let (stride_months, stride_days, stride_micros) = match &args[0] {
                Value::Interval { months, days, micros, kind } => (*months, *days, *micros),
                Value::Text(s) => match spg_sql::parser::parse_interval_text(s) {
                    Some(parts) => parts,
                    None => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "date_bin(): cannot parse stride interval {s:?}"
                            ),
                        });
                    }
                },
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "date_bin(): stride must be interval, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if stride_months != 0 {
                return Err(EvalError::TypeMismatch {
                    detail: "timestamps cannot be binned into intervals containing months or years".into(),
                });
            }
            const DAY_US: i64 = 24 * 60 * 60 * 1_000_000;
            let stride_us: i64 = i64::from(stride_days) * DAY_US + stride_micros;
            if stride_us <= 0 {
                return Err(EvalError::TypeMismatch {
                    detail: "date_bin(): stride must be positive".into(),
                });
            }
            // v7.39 (read01 round 114) — PG's date_bin resolves a `date` arg to
            // the timestamptz overload (like date_trunc), so a date is UTC
            // midnight micros. The result type is tagged timestamptz in
            // `describe`, giving the `+00` on the way out.
            let ts_us = match &args[1] {
                Value::Timestamp(t) => *t,
                Value::Date(d) => i64::from(*d) * 86_400_000_000,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "date_bin(): ts must be timestamp, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let origin_us = match &args[2] {
                Value::Timestamp(t) => *t,
                Value::Date(d) => i64::from(*d) * 86_400_000_000,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "date_bin(): origin must be timestamp, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let delta = ts_us - origin_us;
            let bins = delta.div_euclid(stride_us);
            let binned = origin_us + bins * stride_us;
            Ok(Value::Timestamp(binned))
        }
        "date_part" => date_part(args),
        // v7.37.17 (17.6 siblings) — isfinite(date|timestamp|interval)
        // returns whether the value is finite (not ±infinity). SPG
        // doesn't store infinite date/timestamp sentinels, so
        // everything stored is finite → true. Float args check
        // f64::is_finite for the numeric overload some drivers emit.
        // MySQL date accessors — dayname / monthname / dayofweek /
        // dayofyear / weekofyear / last_day / datediff. All real,
        // computed on days-since-epoch via civil_from_days.
        "dayname" | "monthname" | "dayofweek" | "dayofyear" | "weekofyear"
        | "last_day" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let days: i32 = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Date(d) => *d,
                Value::Timestamp(us) => {
                    (us.div_euclid(86_400_000_000)) as i32
                }
                Value::Text(s) => {
                    match super::format::parse_date_literal(s) {
                        Some(d) => d,
                        None => {
                            return Err(EvalError::TypeMismatch {
                                detail: alloc::format!(
                                    "{name}(): invalid date {s:?}"
                                ),
                            });
                        }
                    }
                }
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "{name}() needs date, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let (y, m, d) = super::civil_from_days(days);
            match name {
                "dayname" => {
                    const NAMES: [&str; 7] = [
                        "Monday", "Tuesday", "Wednesday", "Thursday",
                        "Friday", "Saturday", "Sunday",
                    ];
                    // 1970-01-01 was a Thursday (index 3).
                    let idx = (i64::from(days) + 3).rem_euclid(7) as usize;
                    Ok(Value::text::<String>(NAMES[idx].into()))
                }
                "monthname" => {
                    const NAMES: [&str; 12] = [
                        "January", "February", "March", "April", "May",
                        "June", "July", "August", "September", "October",
                        "November", "December",
                    ];
                    Ok(Value::text::<String>(NAMES[m as usize - 1].into()))
                }
                "dayofweek" => {
                    // MySQL: 1 = Sunday .. 7 = Saturday.
                    let idx = (i64::from(days) + 4).rem_euclid(7);
                    Ok(Value::Int(idx as i32 + 1))
                }
                "dayofyear" => {
                    let jan1 = super::days_from_civil(y, 1, 1);
                    Ok(Value::Int(days - jan1 + 1))
                }
                // v7.39 (round 378) — WEEKOFYEAR is WEEK(date, 3): ISO-8601,
                // week 1 holds the year's first Thursday.
                "weekofyear" => Ok(Value::Int(
                    super::datetime::mysql_calc_week(days, 3).1 as i32,
                )),
                "last_day" => {
                    let next_month = if m == 12 {
                        super::days_from_civil(y + 1, 1, 1)
                    } else {
                        super::days_from_civil(y, m + 1, 1)
                    };
                    let _ = d;
                    Ok(Value::Date(next_month - 1))
                }
                _ => unreachable!(),
            }
        }
        // MySQL quote(str) — single-quoted literal with backslash
        // escaping; SQL NULL renders as the word NULL (no quotes).
        "quote" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("quote"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::text::<String>("NULL".into())),
                Value::Text(s) => {
                    let mut out = alloc::string::String::with_capacity(s.len() + 2);
                    out.push('\'');
                    for c in s.chars() {
                        match c {
                            '\'' => out.push_str("\\'"),
                            '\\' => out.push_str("\\\\"),
                            '\0' => out.push_str("\\0"),
                            '\u{1a}' => out.push_str("\\Z"),
                            other => out.push(other),
                        }
                    }
                    out.push('\'');
                    Ok(Value::text(out))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "quote() needs text, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // MySQL export_set(bits, on, off[, separator[, n_bits]]) —
        // one on/off string per bit, LSB first.
        "export_set" => {
            if !(3..=5).contains(&args.len()) {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("export_set"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let bits = match &args[0] {
                Value::Int(n) => *n as i64 as u64,
                Value::BigInt(n) => *n as u64,
                Value::SmallInt(n) => *n as i64 as u64,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "export_set() bits must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let text_of = |v: &Value<'_>, what: &str| -> Result<alloc::string::String, EvalError> {
                match v {
                    Value::Text(s) => Ok(s.as_ref().into()),
                    other => Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "export_set() {what} must be text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                }
            };
            let on = text_of(&args[1], "on")?;
            let off = text_of(&args[2], "off")?;
            let sep = match args.get(3) {
                Some(v) => text_of(v, "separator")?,
                None => ",".into(),
            };
            let n_bits = match args.get(4) {
                Some(Value::Int(n)) => (*n).clamp(0, 64) as u32,
                Some(Value::BigInt(n)) => (*n).clamp(0, 64) as u32,
                Some(Value::SmallInt(n)) => i32::from(*n).clamp(0, 64) as u32,
                None => 64,
                Some(other) => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "export_set() n_bits must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let mut parts = alloc::vec::Vec::with_capacity(n_bits as usize);
            for i in 0..n_bits {
                parts.push(if bits & (1u64 << i) != 0 {
                    on.clone()
                } else {
                    off.clone()
                });
            }
            Ok(Value::text(parts.join(&sep)))
        }
        // MySQL make_set(bits, str1, str2, ...) — the strings whose
        // bit is set, comma-joined; NULL members skipped.
        "make_set" => {
            if args.len() < 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("make_set"), types: arg_type_list(args) });
            }
            let bits = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Int(n) => *n as i64 as u64,
                Value::BigInt(n) => *n as u64,
                Value::SmallInt(n) => *n as i64 as u64,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "make_set() bits must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let mut parts: alloc::vec::Vec<&str> = alloc::vec::Vec::new();
            for (i, member) in args[1..].iter().enumerate() {
                if bits & (1u64 << i) != 0 {
                    if let Value::Text(s) = member {
                        parts.push(s.as_ref());
                    }
                }
            }
            Ok(Value::text(parts.join(",")))
        }
        // MySQL bare date-component accessors — day / dayofmonth /
        // month / year / weekday / week. The single most common
        // MySQL report shape (`SELECT MONTH(created_at) ...`).
        "day" | "dayofmonth" | "month" | "year" | "weekday" | "week" => {
            if args.is_empty() || args.len() > 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let days: i32 = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Date(d) => *d,
                Value::Timestamp(us) => (us.div_euclid(86_400_000_000)) as i32,
                Value::Text(s) => match super::format::parse_date_literal(s) {
                    Some(d) => d,
                    None => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "{name}(): invalid date {s:?}"
                            ),
                        });
                    }
                },
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "{name}() needs date, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let (y, m, d) = super::civil_from_days(days);
            match name {
                "day" | "dayofmonth" => Ok(Value::Int(d as i32)),
                "month" => Ok(Value::Int(m as i32)),
                "year" => Ok(Value::Int(y)),
                // MySQL WEEKDAY: 0 = Monday .. 6 = Sunday.
                "weekday" => {
                    Ok(Value::Int((i64::from(days) + 3).rem_euclid(7) as i32))
                }
                // v7.39 (round 378) — WEEK(date [, mode]) honours the full
                // 0..7 mode set; SPG previously ignored the mode and always
                // computed mode 0.
                "week" => {
                    let mode = match args.get(1) {
                        Some(Value::Int(n)) => *n as u32,
                        Some(Value::SmallInt(n)) => u32::from(*n as u16),
                        Some(Value::BigInt(n)) => *n as u32,
                        _ => 0,
                    };
                    Ok(Value::Int(
                        super::datetime::mysql_calc_week(days, mode).1 as i32,
                    ))
                }
                _ => unreachable!(),
            }
        }
        // MySQL bare time-component accessors — hour / minute /
        // second on time text or timestamps.
        "hour" | "minute" | "second" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let us: i64 = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Timestamp(t) => t.rem_euclid(86_400_000_000),
                Value::Text(s) => {
                    // '[-]H:MM:SS[.ffffff]' — reuse the simple split;
                    // hour may exceed 24 for MySQL TIME values.
                    let body = s.trim().trim_start_matches('-');
                    let mut parts = body.split(':');
                    let h: i64 = parts
                        .next()
                        .and_then(|p| p.parse().ok())
                        .ok_or_else(|| EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "{name}(): invalid time {s:?}"
                            ),
                        })?;
                    let m: i64 =
                        parts.next().unwrap_or("0").parse().unwrap_or(0);
                    let sec_part = parts.next().unwrap_or("0");
                    let sec: i64 = sec_part
                        .split_once('.')
                        .map_or(sec_part, |(w, _)| w)
                        .parse()
                        .unwrap_or(0);
                    h * 3_600_000_000 + m * 60_000_000 + sec * 1_000_000
                }
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "{name}() needs time, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            match name {
                "hour" => Ok(Value::Int((us / 3_600_000_000) as i32)),
                "minute" => Ok(Value::Int(((us / 60_000_000) % 60) as i32)),
                "second" => Ok(Value::Int(((us / 1_000_000) % 60) as i32)),
                _ => unreachable!(),
            }
        }
        // MySQL period_add(P, N) / period_diff(P1, P2) — YYYYMM
        // period arithmetic.
        "period_add" | "period_diff" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let period_of = |v: &Value<'_>| -> Option<i64> {
                let p = match v {
                    Value::Int(n) => i64::from(*n),
                    Value::BigInt(n) => *n,
                    Value::SmallInt(n) => i64::from(*n),
                    _ => return None,
                };
                // YYMM shorthand → 20YY/19YY like MySQL.
                let p = if p < 10_000 {
                    let yy = p / 100;
                    let mm = p % 100;
                    if yy < 70 { (2000 + yy) * 100 + mm } else { (1900 + yy) * 100 + mm }
                } else {
                    p
                };
                Some(p)
            };
            let months_of = |p: i64| -> i64 { (p / 100) * 12 + (p % 100) - 1 };
            match name {
                "period_add" => {
                    let (Some(p), n) = (
                        period_of(&args[0]),
                        match &args[1] {
                            Value::Int(n) => i64::from(*n),
                            Value::BigInt(n) => *n,
                            Value::SmallInt(n) => i64::from(*n),
                            _ => {
                                return Err(EvalError::TypeMismatch {
                                    detail: "period_add() takes integers".into(),
                                });
                            }
                        },
                    ) else {
                        return Err(EvalError::TypeMismatch {
                            detail: "period_add() takes integers".into(),
                        });
                    };
                    let total = months_of(p) + n;
                    Ok(Value::BigInt(
                        (total.div_euclid(12)) * 100 + total.rem_euclid(12) + 1,
                    ))
                }
                "period_diff" => {
                    let (Some(a), Some(b)) =
                        (period_of(&args[0]), period_of(&args[1]))
                    else {
                        return Err(EvalError::TypeMismatch {
                            detail: "period_diff() takes integers".into(),
                        });
                    };
                    Ok(Value::BigInt(months_of(a) - months_of(b)))
                }
                _ => unreachable!(),
            }
        }
        // MySQL time-of-day arithmetic — time_to_sec / sec_to_time /
        // maketime / addtime / subtime / timediff / microsecond.
        // SPG carries TIME as text; these parse '[-]H:MM:SS[.ffffff]'
        // into signed microseconds and format back (hours may exceed
        // 24, like MySQL's TIME type).
        // v7.39 (round 418) — MySQL's TWO-argument `TIMESTAMP(date, time)`
        // composes a DATETIME by adding the time to the date (the time may be
        // negative or exceed 24h, rolling the date: `TIMESTAMP('2020-01-05',
        // '25:00:00')` is 2020-01-06 01:00:00). The ONE-arg spelling is a
        // cast and is handled before function dispatch, so only the 2-arg
        // form lands here. MySQL only — PG has no `timestamp(a, b)` function.
        "timestamp" if ctx.mysql_dialect && args.len() == 2 => {
            if args.iter().any(|a| matches!(a, Value::Null)) {
                return Ok(Value::Null);
            }
            let Some(base) = mysql_datetime_us(&args[0]) else {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "timestamp(): first argument must be a date or datetime, got {}",
                        crate::conversions::pg_type_name_for_error_opt(args[0].data_type())
                    ),
                });
            };
            // The time operand rides the same reader ADDTIME uses.
            let Some(offset) = mysql_time_operand_us(&args[1]) else {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "timestamp(): second argument must be a time, got {}",
                        crate::conversions::pg_type_name_for_error_opt(args[1].data_type())
                    ),
                });
            };
            Ok(Value::text(format_datetime_us(base + offset)))
        }
        "time_to_sec" | "sec_to_time" | "maketime" | "addtime" | "subtime"
        | "timediff" | "microsecond" => {
            fn parse_time_us(s: &str) -> Option<i64> {
                let s = s.trim();
                let (neg, body) = match s.strip_prefix('-') {
                    Some(rest) => (true, rest),
                    None => (false, s),
                };
                let mut parts = body.split(':');
                let h: i64 = parts.next()?.parse().ok()?;
                let m: i64 = parts.next().unwrap_or("0").parse().ok()?;
                let sec_part = parts.next().unwrap_or("0");
                let (sec_s, frac_s) =
                    sec_part.split_once('.').unwrap_or((sec_part, ""));
                let sec: i64 = sec_s.parse().ok()?;
                let mut frac_padded = alloc::string::String::from(frac_s);
                while frac_padded.len() < 6 {
                    frac_padded.push('0');
                }
                frac_padded.truncate(6);
                let micros: i64 = if frac_padded.is_empty() {
                    0
                } else {
                    frac_padded.parse().ok()?
                };
                let total =
                    h * 3_600_000_000 + m * 60_000_000 + sec * 1_000_000 + micros;
                Some(if neg { -total } else { total })
            }
            fn format_time_us(us: i64) -> alloc::string::String {
                let neg = us < 0;
                let abs = us.unsigned_abs();
                let h = abs / 3_600_000_000;
                let m = (abs / 60_000_000) % 60;
                let s = (abs / 1_000_000) % 60;
                let frac = abs % 1_000_000;
                let sign = if neg { "-" } else { "" };
                if frac == 0 {
                    alloc::format!("{sign}{h:02}:{m:02}:{s:02}")
                } else {
                    alloc::format!("{sign}{h:02}:{m:02}:{s:02}.{frac:06}")
                }
            }
            let time_arg = |v: &Value<'_>,
                            what: &str|
             -> Result<Option<i64>, EvalError> {
                match v {
                    Value::Null => Ok(None),
                    Value::Text(s) => {
                        parse_time_us(s).map(Some).ok_or_else(|| {
                            EvalError::TypeMismatch {
                                detail: alloc::format!(
                                    "{what}: invalid time {s:?}"
                                ),
                            }
                        })
                    }
                    Value::Timestamp(us) => {
                        Ok(Some(us.rem_euclid(86_400_000_000)))
                    }
                    // v7.39 (round 636) — an actual TIME value. Text and
                    // timestamp were accepted and `Value::Time` was not, so
                    // `microsecond(TIME '01:02:03.456789')` answered
                    // "needs time, got time without time zone" — a sentence
                    // that argues with itself. Found by pinning the four
                    // crashes this round fixed.
                    Value::Time(us) => Ok(Some(*us)),
                    Value::TimeTz { us, .. } => Ok(Some(*us)),
                    other => Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "{what}: needs time, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                }
            };
            match name {
                "time_to_sec" => {
                    // v7.39 (round 636) — see `microsecond`: indexing args[0]
                    // with no arity check took the server down on a zero-arg
                    // call.
                    let Some(first) = args.first() else {
                        return Err(EvalError::WrongArity { name: alloc::string::String::from("time_to_sec"), types: arg_type_list(args) });
                    };
                    let Some(us) = time_arg(first, "time_to_sec()")? else {
                        return Ok(Value::Null);
                    };
                    Ok(Value::BigInt(us.div_euclid(1_000_000)))
                }
                "sec_to_time" => {
                    // v7.39 (round 636) — same class.
                    if args.is_empty() {
                        return Err(EvalError::WrongArity { name: alloc::string::String::from("sec_to_time"), types: arg_type_list(args) });
                    }
                    let secs = match &args[0] {
                        Value::Null => return Ok(Value::Null),
                        Value::Int(n) => i64::from(*n),
                        Value::BigInt(n) => *n,
                        Value::SmallInt(n) => i64::from(*n),
                        other => {
                            return Err(EvalError::TypeMismatch {
                                detail: alloc::format!(
                                    "sec_to_time() needs integer, got {}",
                                    crate::conversions::pg_type_name_for_error_opt(other.data_type())
                                ),
                            });
                        }
                    };
                    Ok(Value::text(format_time_us(secs * 1_000_000)))
                }
                "maketime" => {
                    if args.len() != 3 {
                        return Err(EvalError::WrongArity { name: alloc::string::String::from("maketime"), types: arg_type_list(args) });
                    }
                    if args.iter().any(|v| matches!(v, Value::Null)) {
                        return Ok(Value::Null);
                    }
                    let int_of = |v: &Value<'_>| -> Option<i64> {
                        match v {
                            Value::Int(n) => Some(i64::from(*n)),
                            Value::BigInt(n) => Some(*n),
                            Value::SmallInt(n) => Some(i64::from(*n)),
                            _ => None,
                        }
                    };
                    let (Some(h), Some(m), Some(s)) = (
                        int_of(&args[0]),
                        int_of(&args[1]),
                        int_of(&args[2]),
                    ) else {
                        return Err(EvalError::TypeMismatch {
                            detail: "maketime() takes 3 integer args".into(),
                        });
                    };
                    if !(0..=59).contains(&m) || !(0..=59).contains(&s) {
                        return Ok(Value::Null);
                    }
                    let sign = if h < 0 { -1 } else { 1 };
                    let us = sign
                        * (h.abs() * 3_600_000_000
                            + m * 60_000_000
                            + s * 1_000_000);
                    Ok(Value::text(format_time_us(us)))
                }
                "addtime" | "subtime" | "timediff" => {
                    if args.len() != 2 {
                        return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
                    }
                    // v7.39 (round 418) — MySQL's ADDTIME / SUBTIME accept a
                    // DATETIME as the first operand and return a DATETIME
                    // (`ADDTIME('2020-01-05 23:00:00','02:00:00')` rolls into
                    // the 6th); TIMEDIFF over two DATETIMEs is their full
                    // difference as a TIME. A datetime paired with a bare
                    // time on the OTHER side is NULL, as MariaDB answers.
                    // The old code read every operand as a time-of-day, so a
                    // datetime string errored "invalid time".
                    let da = mysql_datetime_us(&args[0]);
                    let db = mysql_datetime_us(&args[1]);
                    if let Some(a_us) = da {
                        return Ok(match name {
                            // dt ± time -> datetime
                            "addtime" | "subtime" if db.is_none() => {
                                let Some(t) = time_arg(&args[1], name)? else {
                                    return Ok(Value::Null);
                                };
                                let signed = if name == "addtime" { t } else { -t };
                                Value::text(format_datetime_us(a_us + signed))
                            }
                            // dt - dt -> time difference
                            "timediff" if db.is_some() => {
                                Value::text(format_time_us(a_us - db.unwrap_or(0)))
                            }
                            // dt paired with the wrong shape on the other side
                            _ => Value::Null,
                        });
                    }
                    if db.is_some() {
                        // time <op> datetime — MariaDB answers NULL.
                        return Ok(Value::Null);
                    }
                    let (Some(a), Some(b)) = (
                        time_arg(&args[0], name)?,
                        time_arg(&args[1], name)?,
                    ) else {
                        return Ok(Value::Null);
                    };
                    let result = match name {
                        "addtime" => a + b,
                        "subtime" | "timediff" => a - b,
                        _ => unreachable!(),
                    };
                    Ok(Value::text(format_time_us(result)))
                }
                "microsecond" => {
                    // v7.39 (round 636) — `SELECT microsecond()` indexed
                    // args[0] with no arity check and panicked, taking the
                    // whole server down, not just the connection. Same class
                    // as round 626's to_char crash: a user-reachable index
                    // out of bounds.
                    if args.len() != 1 {
                        return Err(EvalError::WrongArity { name: alloc::string::String::from("microsecond"), types: arg_type_list(args) });
                    }
                    let Some(us) = time_arg(&args[0], "microsecond()")? else {
                        return Ok(Value::Null);
                    };
                    Ok(Value::Int((us.rem_euclid(1_000_000)) as i32))
                }
                _ => unreachable!(),
            }
        }
        // MySQL quarter / to_days / yearweek — same date-input
        // handling as the accessor batch above.
        "quarter" | "to_days" | "yearweek" => {
            if args.is_empty() || args.len() > 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let days: i32 = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Date(d) => *d,
                Value::Timestamp(us) => (us.div_euclid(86_400_000_000)) as i32,
                Value::Text(s) => match super::format::parse_date_literal(s) {
                    Some(d) => d,
                    None => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "{name}(): invalid date {s:?}"
                            ),
                        });
                    }
                },
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "{name}() needs date, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let (y, m, _d) = super::civil_from_days(days);
            match name {
                "quarter" => Ok(Value::Int(((m - 1) / 3 + 1) as i32)),
                // MySQL TO_DAYS counts from year 0:
                // to_days('1970-01-01') = 719528.
                "to_days" => Ok(Value::BigInt(i64::from(days) + 719_528)),
                // v7.39 (round 378) — YEARWEEK(date [, mode]) honours the
                // mode and always uses the "with year" reckoning (a leading
                // partial week rolls into the previous year's last week), so
                // it forces the WEEK_YEAR bit on. Result is year*100 + week.
                "yearweek" => {
                    let mode = match args.get(1) {
                        Some(Value::Int(n)) => *n as u32,
                        Some(Value::SmallInt(n)) => u32::from(*n as u16),
                        Some(Value::BigInt(n)) => *n as u32,
                        _ => 0,
                    };
                    let (yr, wk) = super::datetime::mysql_calc_week(days, mode | 2);
                    Ok(Value::Int(yr * 100 + wk as i32))
                }
                _ => unreachable!(),
            }
        }
        // MySQL from_days(n) — inverse of to_days.
        "from_days" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("from_days"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Int(n) => Ok(Value::Date(*n - 719_528)),
                Value::BigInt(n) => Ok(Value::Date((*n - 719_528) as i32)),
                Value::SmallInt(n) => {
                    Ok(Value::Date(i32::from(*n) - 719_528))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "from_days() needs integer, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // MySQL makedate(year, dayofyear) — dayofyear must be ≥ 1;
        // 0 or negative → NULL (MySQL semantics).
        "makedate" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("makedate"), types: arg_type_list(args) });
            }
            let int_of = |v: &Value<'_>| -> Option<i64> {
                match v {
                    Value::Int(n) => Some(i64::from(*n)),
                    Value::BigInt(n) => Some(*n),
                    Value::SmallInt(n) => Some(i64::from(*n)),
                    _ => None,
                }
            };
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let (Some(year), Some(doy)) = (int_of(&args[0]), int_of(&args[1]))
            else {
                return Err(EvalError::TypeMismatch {
                    detail: "makedate() takes 2 integer args".into(),
                });
            };
            if doy < 1 {
                return Ok(Value::Null);
            }
            let jan1 = super::days_from_civil(year as i32, 1, 1);
            Ok(Value::Date(jan1 + doy as i32 - 1))
        }
        // MySQL datediff(a, b) — a - b in days (date parts only).
        "datediff" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("datediff"), types: arg_type_list(args) });
            }
            let to_days = |v: &Value<'_>| -> Result<Option<i32>, EvalError> {
                match v {
                    Value::Null => Ok(None),
                    Value::Date(d) => Ok(Some(*d)),
                    Value::Timestamp(us) => {
                        Ok(Some(us.div_euclid(86_400_000_000) as i32))
                    }
                    Value::Text(s) => super::format::parse_date_literal(s)
                        .map(Some)
                        .ok_or_else(|| EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "datediff(): invalid date {s:?}"
                            ),
                        }),
                    other => Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "datediff() needs dates, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                }
            };
            match (to_days(&args[0])?, to_days(&args[1])?) {
                (Some(a), Some(b)) => Ok(Value::Int(a - b)),
                _ => Ok(Value::Null),
            }
        }
        // MySQL strcmp(a, b) — -1 / 0 / 1 string comparison.
        "strcmp" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("strcmp"), types: arg_type_list(args) });
            }
            match (&args[0], &args[1]) {
                (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
                (Value::Text(a), Value::Text(b)) => {
                    Ok(Value::Int(match a.as_ref().cmp(b.as_ref()) {
                        core::cmp::Ordering::Less => -1,
                        core::cmp::Ordering::Equal => 0,
                        core::cmp::Ordering::Greater => 1,
                    }))
                }
                _ => Err(EvalError::TypeMismatch {
                    detail: "strcmp() takes 2 TEXT args".into(),
                }),
            }
        }
        "isfinite" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("isfinite"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Float(f) => Ok(Value::Bool(f.is_finite())),
                // v7.39 (read01 timestamp.c) — the ±infinity sentinels
                // (i64::MAX/MIN micros, i32::MAX/MIN days) are not finite.
                Value::Date(d) => Ok(Value::Bool(*d != i32::MAX && *d != i32::MIN)),
                Value::Timestamp(t) => {
                    Ok(Value::Bool(*t != i64::MAX && *t != i64::MIN))
                }
                // v7.38.19 — and an interval has the same two, which
                // this arm answered `true` for because until now it had
                // none.
                Value::Interval { kind, .. } => Ok(Value::Bool(kind.is_finite())),
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "isfinite() needs date/timestamp/interval, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — PG 9.4+ make_date / make_time /
        // make_timestamp / make_interval constructors.
        "make_date" => {
            if args.len() != 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("make_date"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            fn int_of(v: &Value<'_>) -> Result<i64, EvalError> {
                match v {
                    Value::Int(n) => Ok(i64::from(*n)),
                    Value::SmallInt(n) => Ok(i64::from(*n)),
                    Value::BigInt(n) => Ok(*n),
                    other => Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "make_date(): needs int, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                }
            }
            let y = int_of(&args[0])?;
            let m = int_of(&args[1])?;
            let d = int_of(&args[2])?;
            // v7.39 (read01 utils/adt, date.c) — a NEGATIVE year is the
            // BC year (make_date(-44,3,15) = 0044-03-15 BC, astronomical
            // year 1-44 = -43); year zero does not exist.
            if y == 0 {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "date field value out of range: {y}-{m:02}-{d:02}"
                    ),
                });
            }
            let y = if y < 0 { y + 1 } else { y };
            // v7.38 (read01) — validate the day against the month's real length
            // so PG's error (not SPG's silent roll-over: `make_date(2024,2,30)`
            // must fail, not become 2024-03-01). Feb honours the leap year.
            let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
            let max_day = match m {
                1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
                4 | 6 | 9 | 11 => 30,
                2 => {
                    if leap {
                        29
                    } else {
                        28
                    }
                }
                _ => 0,
            };
            if !(1..=12).contains(&m) || d < 1 || d > max_day {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "date field value out of range: {y}-{m:02}-{d:02}"
                    ),
                });
            }
            let days = super::days_from_civil(y as i32, m as u32, d as u32);
            Ok(Value::Date(days))
        }
        "make_time" => {
            if args.len() != 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("make_time"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let h = match &args[0] {
                Value::Int(n) => i64::from(*n),
                Value::SmallInt(n) => i64::from(*n),
                Value::BigInt(n) => *n,
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "make_time(): hour must be int".into(),
                    });
                }
            };
            let m = match &args[1] {
                Value::Int(n) => i64::from(*n),
                Value::SmallInt(n) => i64::from(*n),
                Value::BigInt(n) => *n,
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "make_time(): min must be int".into(),
                    });
                }
            };
            let s = match &args[2] {
                Value::Float(f) => *f,
                Value::Int(n) => f64::from(*n),
                Value::SmallInt(n) => f64::from(*n),
                Value::BigInt(n) => *n as f64,
                Value::Numeric { scaled, scale, .. } => {
                    (*scaled as f64) / f64_powi(10.0, i32::from(*scale))
                }
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "make_time(): sec must be numeric".into(),
                    });
                }
            };
            if !(0..=23).contains(&h) || !(0..=59).contains(&m) || !(0.0..60.0).contains(&s) {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "make_time(): invalid time ({h}, {m}, {s})"
                    ),
                });
            }
            let us = h * 3_600_000_000 + m * 60_000_000 + (s * 1_000_000.0) as i64;
            // v7.38 (read01 sweep) — make_time returns TIME (micros-since-
            // midnight), not TIMESTAMP. `Value::Time` is the standalone type;
            // the old Timestamp shape rendered as "1970-01-01 12:30:00" and
            // reported the wrong pg_typeof.
            Ok(Value::Time(us))
        }
        "make_timestamp" | "make_timestamptz" => {
            // v7.39 (round 221) — make_timestamptz takes an optional 7th
            // arg: the zone the wall-clock fields are IN (result = that
            // local time converted to UTC).
            let tz_arg = if name == "make_timestamptz" && args.len() == 7 {
                Some(args[6].clone())
            } else {
                None
            };
            let args = if tz_arg.is_some() { &args[..6] } else { args };
            if args.len() != 6 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            fn int_of(v: &Value<'_>) -> Result<i64, EvalError> {
                match v {
                    Value::Int(n) => Ok(i64::from(*n)),
                    Value::SmallInt(n) => Ok(i64::from(*n)),
                    Value::BigInt(n) => Ok(*n),
                    other => Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "make_timestamp(): needs int, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                }
            }
            let y = int_of(&args[0])?;
            let mo = int_of(&args[1])?;
            let d = int_of(&args[2])?;
            let h = int_of(&args[3])?;
            let mi = int_of(&args[4])?;
            let s = match &args[5] {
                Value::Float(f) => *f,
                Value::Int(n) => f64::from(*n),
                Value::SmallInt(n) => f64::from(*n),
                Value::BigInt(n) => *n as f64,
                Value::Numeric { scaled, scale, .. } => {
                    (*scaled as f64) / f64_powi(10.0, i32::from(*scale))
                }
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "make_timestamp(): sec must be numeric".into(),
                    });
                }
            };
            // v7.38 (read01) — validate the day against the month's real length
            // (leap-aware), matching PG's out-of-range error instead of rolling
            // an invalid date over (`make_timestamp(2024,2,30,...)` must fail).
            let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
            let max_day = match mo {
                1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
                4 | 6 | 9 | 11 => 30,
                2 => {
                    if leap {
                        29
                    } else {
                        28
                    }
                }
                _ => 0,
            };
            if !(1..=12).contains(&mo) || d < 1 || d > max_day {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("date field value out of range: {y}-{mo:02}-{d:02}"),
                });
            }
            if !(0..=23).contains(&h) || !(0..=59).contains(&mi) || !(0.0..60.0).contains(&s) {
                return Err(EvalError::TypeMismatch {
                    detail: "make_timestamp(): time field out of range".into(),
                });
            }
            let days = super::days_from_civil(y as i32, mo as u32, d as u32);
            let us = i64::from(days) * 86_400_000_000
                + h * 3_600_000_000
                + mi * 60_000_000
                + (s * 1_000_000.0) as i64;
            // v7.39 (round 221) — the 7-arg form: `us` is local wall-clock
            // in `tz`; convert to the UTC instant (DST-correct reverse
            // lookup; fixed offsets resolve statically).
            if let Some(tzv) = tz_arg {
                let Value::Text(z) = &tzv else {
                    return Err(EvalError::TypeMismatch {
                        detail: "make_timestamptz(): timezone must be text".into(),
                    });
                };
                let z = z.trim();
                let utc = ctx.zone_local_to_utc(z, us).ok_or_else(|| {
                    EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "make_timestamptz({z:?}): time zone not recognized"
                        ),
                    }
                })?;
                return Ok(Value::Timestamp(utc));
            }
            Ok(Value::Timestamp(us))
        }
        "make_interval" => {
            // make_interval(years, months, weeks, days, hours,
            // mins, secs) — all optional positional (PG uses named
            // args; positional zero-padding accepted here).
            if args.len() > 7 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("make_interval"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            fn num_of(v: Option<&Value<'_>>) -> Result<f64, EvalError> {
                match v {
                    None => Ok(0.0),
                    Some(Value::Int(n)) => Ok(f64::from(*n)),
                    Some(Value::SmallInt(n)) => Ok(f64::from(*n)),
                    Some(Value::BigInt(n)) => Ok(*n as f64),
                    Some(Value::Float(f)) => Ok(*f),
                    Some(Value::Numeric { scaled, scale, .. }) => {
                        Ok((*scaled as f64) / f64_powi(10.0, i32::from(*scale)))
                    }
                    Some(other) => Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "make_interval(): needs numeric, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                }
            }
            let years = num_of(args.first())?;
            let months = num_of(args.get(1))?;
            let weeks = num_of(args.get(2))?;
            let days = num_of(args.get(3))?;
            let hours = num_of(args.get(4))?;
            let mins = num_of(args.get(5))?;
            let secs = num_of(args.get(6))?;
            let total_months = (years * 12.0 + months) as i32;
            let total_days = (weeks * 7.0 + days) as i32;
            let micros = (hours * 3_600_000_000.0
                + mins * 60_000_000.0
                + secs * 1_000_000.0) as i64;
            Ok(Value::Interval {
                months: total_months,
                days: total_days,
                micros,
                kind: spg_storage::IntervalKind::Finite,
            })
        }
        // v7.37.17 (17.6 siblings) — PG 16+ `date_add(ts, interval)`
        // and `date_subtract(ts, interval)`. Same as `ts + interval`
        // and `ts - interval` but as explicit function form (some
        // ORM query builders emit these).
        "date_add" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("date_add"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            // v7.39 (round 350, M7) — a MONTH is a calendar month, not 30
            // days. This arm multiplied months by 30 × 86_400_000_000, so
            // `DATE_ADD('2024-01-31', INTERVAL 1 MONTH)` answered 2024-03-01
            // where MariaDB 11 and PG 18.4 both answer 2024-02-29 (measured;
            // the month is clamped to the target's last day). Silently, on
            // every month-granular date shift there is. The `+ INTERVAL`
            // OPERATOR was always right — this is the same helper it uses.
            // v7.39 (round 373) — a DATE input plus a day-granular interval
            // (no HH:MM:SS part) stays a DATE on MySQL, like DATE_SUB /
            // ADDDATE already do; a time component lifts it to DATETIME.
            let base_is_date = matches!(&args[0], Value::Date(_))
                || matches!(&args[0], Value::Text(s) if !s.contains(':'));
            let base = match &args[0] {
                Value::Timestamp(t) => Some(*t),
                Value::Date(d) => Some(i64::from(*d).saturating_mul(86_400_000_000)),
                // MySQL reads a date STRING here (`DATE_ADD('2024-01-15',
                // INTERVAL 1 DAY)`); PG has no date_add at all.
                Value::Text(t) if ctx.mysql_dialect => {
                    crate::eval::parse_timestamp_literal(t)
                        .or_else(|| crate::eval::parse_date_literal(t)
                            .map(|d| i64::from(d).saturating_mul(86_400_000_000)))
                }
                _ => None,
            };
            match (base, &args[1]) {
                (Some(t), Value::Interval { months, days, micros, kind }) => {
                    let out = crate::eval::add_interval_to_micros(
                        t,
                        i64::from(*months),
                        i64::from(*days),
                        *micros,
                    )?;
                    if base_is_date && *micros == 0 && ctx.mysql_dialect {
                        return Ok(Value::Date(
                            i32::try_from(out.div_euclid(86_400_000_000)).unwrap_or(i32::MAX),
                        ));
                    }
                    Ok(Value::Timestamp(out))
                }
                (_, b) => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "date_add() needs (timestamp|date, interval), got ({:?}, {:?})",
                        args[0].data_type(),
                        b.data_type()
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — MySQL ADDDATE / SUBDATE /
        // DATE_SUB. The bare-integer second argument means days
        // (MySQL's ADDDATE(d, 31) shorthand); intervals shift like
        // date_add. Results follow MySQL: DATE + day-granular shift
        // stays a DATE, anything else is a TIMESTAMP.
        "adddate" | "subdate" | "date_sub" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let sign: i64 = if name == "adddate" { 1 } else { -1 };
            let base_is_date = matches!(&args[0], Value::Date(_))
                || matches!(&args[0], Value::Text(s) if !s.contains(':'));
            let base = super::datetime::text_or_temporal_micros(&args[0], name)?;
            // v7.39 (round 350, M7) — a MONTH is a calendar month here too.
            // It was 30 × 86_400_000_000, so `DATE_SUB('2024-03-31',
            // INTERVAL 1 MONTH)` answered 2024-03-01 where MariaDB 11 and
            // PG 18.4 both answer 2024-02-29 (measured). The month-granular
            // path now runs through the same helper the `+ INTERVAL`
            // operator uses, which clamps to the target month's last day.
            let (out, day_granular) = match &args[1] {
                Value::Int(n) => (
                    base.saturating_add(sign.saturating_mul(i64::from(*n) * 86_400_000_000)),
                    true,
                ),
                Value::SmallInt(n) => (
                    base.saturating_add(sign.saturating_mul(i64::from(*n) * 86_400_000_000)),
                    true,
                ),
                Value::BigInt(n) => (
                    base.saturating_add(sign.saturating_mul(n.saturating_mul(86_400_000_000))),
                    true,
                ),
                Value::Interval {
                    months,
                    days,
                    micros,
                    kind,
                } => (
                    crate::eval::add_interval_to_micros(
                        base,
                        sign.saturating_mul(i64::from(*months)),
                        sign.saturating_mul(i64::from(*days)),
                        sign.saturating_mul(*micros),
                    )?,
                    *micros == 0,
                ),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "{name}() second arg must be days or interval, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if base_is_date && day_granular {
                Ok(Value::Date(
                    i32::try_from(out.div_euclid(86_400_000_000)).unwrap_or(i32::MAX),
                ))
            } else {
                Ok(Value::Timestamp(out))
            }
        }
        "date_subtract" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("date_subtract"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            // v7.39 (round 350, M7) — calendar months here as well.
            let base = match &args[0] {
                Value::Timestamp(t) => Some(*t),
                Value::Date(d) => Some(i64::from(*d).saturating_mul(86_400_000_000)),
                _ => None,
            };
            match (base, &args[1]) {
                (Some(t), Value::Interval { months, days, micros, kind }) => {
                    let out = crate::eval::add_interval_to_micros(
                        t,
                        -i64::from(*months),
                        -i64::from(*days),
                        -*micros,
                    )?;
                    Ok(Value::Timestamp(out))
                }
                (_, b) => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "date_subtract() needs (timestamp|date, interval), got ({:?}, {:?})",
                        args[0].data_type(),
                        b.data_type()
                    ),
                }),
            }
        }
        // v7.39 (round 518) — `age(xid)` is how far back a transaction id
        // is from the current one; it errored with "age() needs DATE or
        // TIMESTAMP" because only the temporal overload existed.
        // v7.39 (round 640) — …and the two-arg shape, because the clock
        // rewrite turns a one-arg `age(x)` into `age(midnight, x)` unless
        // it can tell from the SYNTAX that x is a transaction id. It
        // recognised an integer literal and an `::xid` cast and nothing
        // else, so `age(relfrozenxid)` — the call the overload exists
        // for — was rewritten into the temporal path and failed there.
        // Deciding from the VALUE costs nothing and covers every
        // expression that produces one; PG's real two-arg `age` takes two
        // timestamps, so a trailing xid cannot be anything else.
        "age" if (args.len() == 1 && matches!(&args[0], Value::Xid(_)))
            || (args.len() == 2 && matches!(&args[1], Value::Xid(_))) =>
        {
            let Some(Value::Xid(x)) = args.last() else {
                unreachable!()
            };
            let now = ctx
                .engine
                .map_or(u64::from(*x), |e| e.current_snapshot().version);
            // v7.39 (round 640) — `integer`, which is what PG's age(xid)
            // returns; SPG answered bigint. The distance cannot exceed
            // the 32-bit id space anyway.
            Ok(Value::Int(
                i32::try_from(now.saturating_sub(u64::from(*x))).unwrap_or(i32::MAX),
            ))
        }
        "age" => age(args),
        // mxid_age(xid) — multixact wraparound distance. SPG has no
        // multixact machinery (single-writer model) → honestly 0.
        //
        // v7.39 (round 668) — that rationale holds for an xid and only for
        // an xid. It used to cite "the same rationale as the age(xid)
        // overload", which was a misreading: `age(xid)` computes a real
        // distance from the current snapshot and always has. A bare integer
        // is not an xid in either function, and PG says so
        // (`function mxid_age(integer) does not exist`).
        "mxid_age" => match args.first() {
            Some(Value::Null) | None => Ok(Value::Null),
            Some(Value::SmallInt(_) | Value::Int(_) | Value::BigInt(_)) => {
                let n = match args.first() {
                    Some(Value::SmallInt(_)) => "smallint",
                    Some(Value::BigInt(_)) => "bigint",
                    _ => "integer",
                };
                Err(EvalError::TypeMismatch {
                    detail: alloc::format!("function mxid_age({n}) does not exist"),
                })
            }
            _ => Ok(Value::Int(0)),
        },
        "to_char" => to_char(args),
        // v7.37.17 (17.6 siblings) — PG's `to_number(text, fmt)`
        // parses a formatted numeric string. Real implementation
        // strips the format-marker characters ($, ',', ' ', 'D',
        // 'G') and parses the residue as a float. The `fmt` arg
        // is used for validation-shape but the parse is
        // permissive since many callers pass '9G999D99' style
        // masks that we can safely ignore.
        "to_number" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("to_number"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let raw = match &args[0] {
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "to_number(): needs text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let fmt = match &args[1] {
                Value::Text(s) => s.to_string(),
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "to_number(): fmt must be text".into(),
                    });
                }
            };
            let fmt_up = fmt.to_ascii_uppercase();
            // v7.39 (read01 formatting.c) — RN reads a Roman numeral
            // (standard form, PG's roman_to_int validation); a
            // non-Roman input errors like PG.
            if fmt_up.contains("RN") {
                return match roman_numeral_to_int(raw.trim()) {
                    Some(v) => Ok(Value::Numeric {
                        scaled: i128::from(v),
                        scale: 0,
                        kind: spg_storage::NumericKind::Finite,
                    }),
                    None => Err(EvalError::TypeMismatch {
                        detail: "invalid Roman numeral".into(),
                    }),
                };
            }
            // v7.39 (read01 formatting.c) — sign channels beyond a plain
            // leading minus need their format token, like PG: `<n>` is
            // negative only under PR; a trailing sign only under
            // MI/PL/SG/S.
            let trimmed = raw.trim();
            let mut neg = false;
            let mut body = trimmed;
            if fmt_up.contains("PR")
                && body.starts_with('<')
                && body.ends_with('>')
            {
                neg = true;
                body = &body[1..body.len() - 1];
            } else if fmt_up.contains("MI")
                || fmt_up.contains("SG")
                || fmt_up.contains("PL")
                || fmt_up.contains('S')
            {
                if let Some(b) = body.strip_suffix('-') {
                    neg = true;
                    body = b;
                } else if let Some(b) = body.strip_suffix('+') {
                    body = b;
                }
            }
            // Strip locale + presentation chars from the remaining body.
            let mut cleaned = alloc::string::String::new();
            for c in body.chars() {
                if c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E') {
                    cleaned.push(c);
                } else if c == '-' && cleaned.is_empty() && !neg {
                    neg = true;
                } else if c == '+' && cleaned.is_empty() {
                    // explicit plus — ignore
                }
            }
            if cleaned.is_empty() {
                // v7.39.2 — PostgreSQL's own words. `to_number` there
                // extracts per the format and hands the leftover to
                // `numeric_in`, which fails on the blank it is given:
                // `invalid input syntax for type numeric: " "`, one
                // space, whatever the input and whatever the format
                // width (measured on 18.6 with '9', '999' and '99999').
                // SPG named its own function and echoed the input,
                // which is neither PostgreSQL's wording nor its
                // SQLSTATE class.
                return Err(EvalError::TypeMismatch {
                    detail: alloc::string::String::from(
                        "invalid input syntax for type numeric: \" \"",
                    ),
                });
            }
            if neg {
                cleaned.insert(0, '-');
            }
            // v7.38 (read01 P6.02) — PG's to_number returns `numeric`, not a
            // float; parse into the exact (scaled, scale) representation so
            // long / high-precision inputs don't lose digits to f64.
            match crate::numeric::parse_numeric_text(&cleaned) {
                Some((scaled, scale)) => Ok(Value::Numeric { scaled, scale, kind: spg_storage::NumericKind::Finite }),
                None => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "invalid input syntax for type numeric: \"{cleaned}\""
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — fuzzystrmatch soundex(text)
        // returns the 4-char Soundex code (Russell / Odell 1918
        // classic). PG's fuzzystrmatch extension emits this. Used
        // by name-search / duplicate-detection ORM queries and by
        // pg_trgm's alt-search paths.
        "soundex" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("soundex"), types: arg_type_list(args) });
            }
            let s = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "soundex(): needs text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            fn code(c: char) -> Option<char> {
                match c.to_ascii_uppercase() {
                    'B' | 'F' | 'P' | 'V' => Some('1'),
                    'C' | 'G' | 'J' | 'K' | 'Q' | 'S' | 'X' | 'Z' => Some('2'),
                    'D' | 'T' => Some('3'),
                    'L' => Some('4'),
                    'M' | 'N' => Some('5'),
                    'R' => Some('6'),
                    _ => None,
                }
            }
            let mut chars = s.chars().filter(|c| c.is_ascii_alphabetic()).peekable();
            let mut out = alloc::string::String::new();
            let Some(first) = chars.next() else {
                return Ok(Value::text::<String>(String::new()));
            };
            out.push(first.to_ascii_uppercase());
            let mut last_code = code(first);
            for c in chars {
                let cur = code(c);
                if let Some(cv) = cur
                    && cur != last_code
                {
                    out.push(cv);
                    if out.len() >= 4 {
                        break;
                    }
                }
                if cur.is_some() {
                    last_code = cur;
                } else {
                    // Vowels + h + w — do NOT reset last_code so
                    // classic PG matches ('HERMAN' → 'H655', not
                    // 'H6555').
                    if !matches!(c.to_ascii_uppercase(), 'H' | 'W') {
                        last_code = None;
                    }
                }
            }
            while out.len() < 4 {
                out.push('0');
            }
            Ok(Value::text(out))
        }
        // v7.37.17 (17.6 siblings) — fuzzystrmatch difference(a, b)
        // computes Soundex codes of both inputs and returns how
        // many characters (0-4) of the two codes match. Common
        // ORM idiom for name-similarity thresholds.
        "difference" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("difference"), types: arg_type_list(args) });
            }
            fn soundex_str(v: &Value<'_>) -> Result<Option<alloc::string::String>, EvalError> {
                let s = match v {
                    Value::Null => return Ok(None),
                    Value::Text(s) => s.to_string(),
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "difference(): needs text, got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                };
                // Reuse the soundex encoder inline (same as the
                // arm below).
                fn code(c: char) -> Option<char> {
                    match c.to_ascii_uppercase() {
                        'B' | 'F' | 'P' | 'V' => Some('1'),
                        'C' | 'G' | 'J' | 'K' | 'Q' | 'S' | 'X' | 'Z' => Some('2'),
                        'D' | 'T' => Some('3'),
                        'L' => Some('4'),
                        'M' | 'N' => Some('5'),
                        'R' => Some('6'),
                        _ => None,
                    }
                }
                let mut chars = s.chars().filter(|c| c.is_ascii_alphabetic());
                let mut out = alloc::string::String::new();
                let Some(first) = chars.next() else {
                    return Ok(Some(alloc::string::String::new()));
                };
                out.push(first.to_ascii_uppercase());
                let mut last_code = code(first);
                for c in chars {
                    let cur = code(c);
                    if let Some(cv) = cur
                        && cur != last_code
                    {
                        out.push(cv);
                        if out.len() >= 4 {
                            break;
                        }
                    }
                    if cur.is_some() {
                        last_code = cur;
                    } else if !matches!(c.to_ascii_uppercase(), 'H' | 'W') {
                        last_code = None;
                    }
                }
                while out.len() < 4 {
                    out.push('0');
                }
                Ok(Some(out))
            }
            let a_code = match soundex_str(&args[0])? {
                None => return Ok(Value::Null),
                Some(s) => s,
            };
            let b_code = match soundex_str(&args[1])? {
                None => return Ok(Value::Null),
                Some(s) => s,
            };
            let matched = a_code
                .chars()
                .zip(b_code.chars())
                .take(4)
                .filter(|(x, y)| x == y)
                .count() as i32;
            Ok(Value::Int(matched))
        }
        // v7.37.17 (17.6 siblings) — fuzzystrmatch extension:
        // levenshtein(a, b [, ins_cost, del_cost, sub_cost])
        // returns edit distance between two texts. Common ORM
        // fuzzy-match idiom + PG regression suite uses this.
        "levenshtein" | "levenshtein_less_equal" => {
            if args.len() < 2 || args.len() > 5 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let a = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "levenshtein(): needs text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let b = match &args[1] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "levenshtein(): needs text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            // Costs default to 1 each (PG's implicit values).
            let a_chars: alloc::vec::Vec<char> = a.chars().collect();
            let b_chars: alloc::vec::Vec<char> = b.chars().collect();
            let m = a_chars.len();
            let n = b_chars.len();
            // 1-D rolling DP row — O(min(m, n)) memory.
            let (short, long_) = if m <= n {
                (&a_chars, &b_chars)
            } else {
                (&b_chars, &a_chars)
            };
            let mut prev: alloc::vec::Vec<i32> =
                (0..=short.len() as i32).collect();
            for j in 1..=long_.len() {
                let mut curr: alloc::vec::Vec<i32> = alloc::vec![0; short.len() + 1];
                curr[0] = j as i32;
                for i in 1..=short.len() {
                    let cost = i32::from(short[i - 1] != long_[j - 1]);
                    curr[i] = (curr[i - 1] + 1)
                        .min(prev[i] + 1)
                        .min(prev[i - 1] + cost);
                }
                prev = curr;
            }
            Ok(Value::Int(prev[short.len()]))
        }
        // v7.37.17 (17.6 siblings) — pg_backup_start / pg_backup_stop
        // (PG 15+) and pg_start_backup / pg_stop_backup (PG < 15
        // legacy names). Used by wal-g / pgbackrest / native
        // basebackup workflows. Return text '0/0' (LSN form) so
        // callers get valid text data — real backup surface will
        // return actual WAL positions once replication ships.
        "pg_backup_start"
        | "pg_start_backup" => Ok(Value::text::<String>("0/0".into())),
        "pg_backup_stop"
        | "pg_stop_backup" => Ok(Value::text::<String>("0/0".into())),
        // pg_is_in_backup — returns bool whether a backup is in
        // progress. SPG has no in-progress backup surface, so
        // always false.
        "pg_is_in_backup" => Ok(Value::Bool(false)),
        // pg_create_restore_point returns the LSN at which a
        // restore-point label was recorded. Return '0/0'.
        "pg_create_restore_point" => Ok(Value::text::<String>("0/0".into())),
        // pg_backup_labels probes basebackup-metadata; return NULL.
        "pg_backup_label" | "pg_backup_labels" => Ok(Value::Null),
        // v7.37.17 (17.6 siblings) — `pg_bytes_pretty` alias for
        // pg_size_pretty (some monitoring tools emit either name).
        "pg_bytes_pretty" => {
            // Delegate to pg_size_pretty by re-dispatching the same
            // arm inline.
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("pg_bytes_pretty"), types: arg_type_list(args) });
            }
            let n: i64 = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::SmallInt(x) => i64::from(*x),
                Value::Int(x) => i64::from(*x),
                Value::BigInt(x) => *x,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "pg_bytes_pretty(): needs numeric, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let (mut val, mut unit) = (n as f64, "bytes");
            const KB: f64 = 1024.0;
            const CROSSOVER: f64 = 10.0 * KB;
            if val.abs() >= CROSSOVER {
                val /= KB;
                unit = "kB";
                if val.abs() >= CROSSOVER {
                    val /= KB;
                    unit = "MB";
                    if val.abs() >= CROSSOVER {
                        val /= KB;
                        unit = "GB";
                        if val.abs() >= CROSSOVER {
                            val /= KB;
                            unit = "TB";
                            if val.abs() >= CROSSOVER {
                                val /= KB;
                                unit = "PB";
                            }
                        }
                    }
                }
            }
            let s = if unit == "bytes" {
                alloc::format!("{n} bytes")
            } else {
                alloc::format!("{} {unit}", val.round() as i64)
            };
            Ok(Value::text(s))
        }
        // v7.37.17 (17.6 siblings) — `pg_object_size(regclass)` /
        // `pg_object_size(oid)` — table + index size sum. Same
        // shape as pg_total_relation_size; ORM introspection
        // often emits this alias.
        "pg_object_size" | "pg_relation_size_pretty" => Ok(Value::BigInt(0)),
        // v7.37.17 (17.6 siblings) — PG's internal hash operator
        // support functions. These map a value to a 32-bit hash
        // used by hash indexes + hash join. Use Rust's DefaultHasher
        // for a deterministic-per-run answer.
        "hashint4" | "hashint2" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Int(n) => {
                    // Inline stable u32 avalanche mix (splitmix-style).
                    let mut state = *n as u32;
                    state = state.wrapping_add(0x9e37_79b1);
                    state = state.wrapping_mul(0x517c_c1b7);
                    state ^= state >> 16;
                    Ok(Value::Int(state as i32))
                }
                Value::SmallInt(n) => Ok(Value::Int((*n as i32).wrapping_mul(0x9e37_79b1u32 as i32))),
                Value::BigInt(n) => Ok(Value::Int(*n as i32)),
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "hashint4() needs integer, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        "hashint8" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("hashint8"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::BigInt(n) => {
                    // XOR-fold 64-bit into 32-bit for PG hash-index compat.
                    let hi = (*n >> 32) as i32;
                    let lo = *n as i32;
                    Ok(Value::Int(hi ^ lo))
                }
                Value::Int(n) => Ok(Value::Int(*n)),
                Value::SmallInt(n) => Ok(Value::Int(*n as i32)),
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "hashint8() needs integer, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        "hashtext" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("hashtext"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Text(s) => {
                    // FNV-1a 32-bit — stable, no dep on stdlib RNG.
                    let mut h: u32 = 0x811c_9dc5;
                    for b in s.as_bytes() {
                        h ^= *b as u32;
                        h = h.wrapping_mul(0x0100_0193);
                    }
                    Ok(Value::Int(h as i32))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "hashtext() needs text, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        "hashbytea" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("hashbytea"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Bytes(b) => {
                    let mut h: u32 = 0x811c_9dc5;
                    for byte in b.iter() {
                        h ^= *byte as u32;
                        h = h.wrapping_mul(0x0100_0193);
                    }
                    Ok(Value::Int(h as i32))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "hashbytea() needs bytea, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — enum introspection stubs.
        // Real semantics thread with the enum type system in
        // v7.40. Callers get parse-through NULL so ORM
        // introspection queries don't crash.
        "enum_first" | "enum_last" | "enum_range" | "enum_range_between" => {
            Ok(Value::Null)
        }
        // v7.37.17 (17.6 siblings) — object identifier text
        // conversion. `to_regclass_text` and `regclass_to_text`
        // both accept an OID or regclass and return the text form.
        // SPG uses table names as regclass keys, so the round-trip
        // is trivial when input is TEXT.
        "regclass_to_text" | "regnamespace_to_text" | "regrole_to_text"
        | "regtype_to_text" | "regoper_to_text" | "regoperator_to_text"
        | "regproc_to_text" | "regprocedure_to_text" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("regclass_to_text"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Text(s) => Ok(Value::text(s.to_string())),
                Value::Int(n) => Ok(Value::text(alloc::format!("{n}"))),
                Value::BigInt(n) => Ok(Value::text(alloc::format!("{n}"))),
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "regclass_to_text(): needs text or int, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — XML surface stubs. Real XML
        // support (xmlparse/xmlelement/xmlserialize/xpath) threads
        // with the xml2/xml crate epic; scalar surface accept-then-
        // NULL preserves parse-through.
        "xmlcomment" => {
            // `xmlcomment(text)` wraps text in <!-- --> and returns
            // it as an xml value. Trivial to implement without a
            // real xml type — return a text-shaped result.
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("xmlcomment"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Text(s) => {
                    if s.contains("--") {
                        return Err(EvalError::TypeMismatch {
                            detail: "xmlcomment(): argument must not contain '--'".into(),
                        });
                    }
                    Ok(Value::text(alloc::format!("<!--{s}-->")))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "xmlcomment(): needs text, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // xml_is_well_formed / _document / _content check syntax
        // of a text-form XML fragment. SPG doesn't ship a real
        // XML parser yet — use a defensive heuristic that returns
        // true only when the input is empty or looks like XML
        // (starts with '<'). Real xml crate integration is queued
        // with the XML epic.
        "xml_is_well_formed"
        | "xml_is_well_formed_document"
        | "xml_is_well_formed_content" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("xml_is_well_formed"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Text(s) => {
                    let t = s.trim();
                    if t.is_empty() {
                        return Ok(Value::Bool(true));
                    }
                    if !t.starts_with('<') || !t.ends_with('>') {
                        return Ok(Value::Bool(false));
                    }
                    // Rough count-tag balance check. Not a real
                    // parser, but rejects obvious garbage.
                    let opens = t.matches('<').count();
                    let closes = t.matches('>').count();
                    Ok(Value::Bool(opens == closes))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "xml_is_well_formed(): needs text, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // xpath / xpath_exists / xmlexists — SETOF or bool result.
        // Return NULL / false until real parser lands.
        "xpath" | "xmlexists" => Ok(Value::Null),
        "xpath_exists" => Ok(Value::Bool(false)),
        // xmltext(text) — PG 16+: escape a string into an XML text
        // node (&, <, > get entity-escaped). Real implementation.
        "xmltext" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("xmltext"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Text(s) => {
                    let mut out = alloc::string::String::with_capacity(s.len());
                    for c in s.chars() {
                        match c {
                            '&' => out.push_str("&amp;"),
                            '<' => out.push_str("&lt;"),
                            '>' => out.push_str("&gt;"),
                            other => out.push(other),
                        }
                    }
                    Ok(Value::text(out))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "xmltext(): needs text, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // xmlelement(name_text, content …) — the parser lowers
        // `XMLELEMENT(NAME ident, …)` to this call with the element name as
        // the first (text) argument. Content args concatenate as the element
        // body: xml-typed content is inserted verbatim, everything else is
        // text-escaped (& < >). No content → a self-closing `<name/>`.
        // v7.39 (read01 xml.c) — XMLPARSE(DOCUMENT|CONTENT text): SPG
        // carries XML as text. A DOCUMENT-mode parse requires a single
        // root element (PG); CONTENT accepts any well-formed fragment.
        "__xmlparse" => {
            let (src, mode) = match args {
                [Value::Null, ..] => return Ok(Value::Null),
                [Value::Text(s), Value::Text(m)] => (s.as_ref(), m.as_ref()),
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "__xmlparse(): text source expected".into(),
                    });
                }
            };
            if mode == "document" {
                // A DOCUMENT must have exactly one top-level element.
                let trimmed = src.trim();
                let ok = trimmed.starts_with('<')
                    && trimmed.ends_with('>')
                    && !trimmed.is_empty();
                if !ok {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "invalid XML document: {src:?}"
                        ),
                    });
                }
            }
            Ok(Value::Xml(alloc::borrow::Cow::Owned(src.to_string())))
        }
        "xmlelement" => {
            if args.is_empty() {
                return Err(EvalError::TypeMismatch {
                    detail: "xmlelement() needs an element name".into(),
                });
            }
            let name = match &args[0] {
                Value::Null => {
                    return Err(EvalError::TypeMismatch {
                        detail: "xmlelement() name must not be NULL".into(),
                    });
                }
                Value::Text(s) => s.to_string(),
                other => value_to_format_text(other),
            };
            let mut body = alloc::string::String::new();
            for arg in &args[1..] {
                match arg {
                    Value::Null => {}
                    Value::Xml(s) => body.push_str(s),
                    other => {
                        for c in value_to_format_text(other).chars() {
                            match c {
                                '&' => body.push_str("&amp;"),
                                '<' => body.push_str("&lt;"),
                                '>' => body.push_str("&gt;"),
                                o => body.push(o),
                            }
                        }
                    }
                }
            }
            let xml = if body.is_empty() {
                alloc::format!("<{name}/>")
            } else {
                alloc::format!("<{name}>{body}</{name}>")
            };
            Ok(Value::Xml(alloc::borrow::Cow::Owned(xml)))
        }
        // xmlforest(name1, val1, name2, val2, …) — the parser lowers
        // `XMLFOREST(value AS name, …)` to alternating name/value args. Each
        // pair yields a `<name>value</name>` element (value text-escaped);
        // a NULL value omits its element. Result is the concatenation.
        "xmlforest" => {
            if args.len() % 2 != 0 {
                return Err(EvalError::TypeMismatch {
                    detail: "xmlforest() expects name/value pairs".into(),
                });
            }
            let mut out = alloc::string::String::new();
            let (pairs, _) = args.as_chunks::<2>();
            for pair in pairs {
                let name = match &pair[0] {
                    Value::Text(s) => s.to_string(),
                    other => value_to_format_text(other),
                };
                match &pair[1] {
                    Value::Null => {}
                    Value::Xml(s) => {
                        out.push_str(&alloc::format!("<{name}>{s}</{name}>"));
                    }
                    other => {
                        let mut body = alloc::string::String::new();
                        for c in value_to_format_text(other).chars() {
                            match c {
                                '&' => body.push_str("&amp;"),
                                '<' => body.push_str("&lt;"),
                                '>' => body.push_str("&gt;"),
                                o => body.push(o),
                            }
                        }
                        out.push_str(&alloc::format!("<{name}>{body}</{name}>"));
                    }
                }
            }
            Ok(Value::Xml(alloc::borrow::Cow::Owned(out)))
        }
        // xmlconcat(xml, ...) — variadic fragment concatenation.
        // NULL args are skipped; all-NULL → NULL (PG semantics).
        "xmlconcat" => {
            let mut out = alloc::string::String::new();
            let mut any = false;
            for arg in args {
                match arg {
                    Value::Null => {}
                    // v7.39 (read01 round 111) — the arguments are `xml` values
                    // (`xmlconcat('<a/>'::xml, '<b/>'::xml)`); the Xml arm was
                    // missing, so every real call errored "needs xml text". Text
                    // stays accepted for the unquoted-literal shape.
                    Value::Xml(s) => {
                        out.push_str(s);
                        any = true;
                    }
                    Value::Text(s) => {
                        out.push_str(s);
                        any = true;
                    }
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "xmlconcat(): needs xml text, got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                }
            }
            if any {
                // PG's xmlconcat returns `xml`, so the result keeps that type —
                // nesting it in xmlelement inlines it instead of escaping it.
                Ok(Value::Xml(alloc::borrow::Cow::Owned(out)))
            } else {
                Ok(Value::Null)
            }
        }
        // XML export family — table_to_xml / query_to_xml /
        // cursor_to_xml / schema_to_xml / database_to_xml + the
        // _and_xmlschema / _to_xmlschema variants. Mapping catalog
        // state into PG's XML Schema output queues with the XML
        // epic; NULL keeps exporter scripts parse-through.
        "table_to_xml"
        | "query_to_xml"
        | "cursor_to_xml"
        | "schema_to_xml"
        | "database_to_xml"
        | "table_to_xmlschema"
        | "query_to_xmlschema"
        | "cursor_to_xmlschema"
        | "schema_to_xmlschema"
        | "database_to_xmlschema"
        | "table_to_xml_and_xmlschema"
        | "query_to_xml_and_xmlschema"
        | "schema_to_xml_and_xmlschema"
        | "database_to_xml_and_xmlschema" => Ok(Value::Null),
        // xmlagg is aggregate; xmlparse / xmlserialize / xmlelement
        // are parser-level constructs (special-case in AST). This
        // arm covers only their scalar synonyms if any driver
        // emits them. (xmlconcat has a real implementation above.)
        // v7.39 (round 520) — `xml(text)` is PG's text-to-xml constructor
        // and answered NULL for everything, so a value cast through it
        // vanished. It keeps the text, as `::xml` does.
        "xml" if args.len() == 1 => match &args[0] {
            Value::Null => Ok(Value::Null),
            Value::Xml(x) => Ok(Value::Xml(alloc::borrow::Cow::Owned(x.to_string()))),
            v => Ok(Value::Xml(alloc::borrow::Cow::Owned(
                crate::eval::value_to_text(v),
            ))),
        },
        "xml" => Ok(Value::Null),
        // v7.37.17 (17.6 siblings) — replication-slot + subscription
        // + progress-info stat probes emitted by postgres_exporter
        // and Prometheus replication-lag scrapes.
        "pg_stat_get_replication_slot"
        | "pg_stat_get_subscription"
        | "pg_stat_get_subscription_stats"
        | "pg_stat_get_slru"
        | "pg_stat_get_progress_info" => Ok(Value::Null),
        // pg_stat_get_wal_senders / _receivers — return NULL for
        // scalar surface; row surface via pg_stat_replication view.
        "pg_stat_get_wal_senders" | "pg_stat_get_wal_receivers" => Ok(Value::Null),
        // pg_stat_get_backend_client_addr fallback (v7.37.17 slice
        // handled parent; keep alt name too).
        "pg_stat_get_client_addr" => Ok(Value::Null),
        // v7.37.17 (17.6 siblings) — PG 16+ pg_input_is_valid(
        // text, type_name) probes whether a text value can be
        // parsed as the given type. Real implementation attempts
        // the cast and reports success.
        "pg_input_is_valid" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("pg_input_is_valid"), types: arg_type_list(args) });
            }
            let (input, ty) = match (&args[0], &args[1]) {
                (Value::Null, _) | (_, Value::Null) => return Ok(Value::Null),
                (Value::Text(s), Value::Text(t)) => (s.to_string(), t.to_ascii_lowercase()),
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "pg_input_is_valid(): both args must be text".into(),
                    });
                }
            };
            // Cover the common builtin types the ORM crowd probes.
            let ok = match ty.as_str() {
                "integer" | "int" | "int4" => input.trim().parse::<i32>().is_ok(),
                "smallint" | "int2" => input.trim().parse::<i16>().is_ok(),
                "bigint" | "int8" => input.trim().parse::<i64>().is_ok(),
                "real" | "float4" | "double precision" | "float8" => {
                    input.trim().parse::<f64>().is_ok()
                }
                "boolean" | "bool" => {
                    matches!(
                        input.trim().to_ascii_lowercase().as_str(),
                        "t" | "true" | "yes" | "on" | "1" |
                        "f" | "false" | "no" | "off" | "0"
                    )
                }
                "text" | "varchar" | "character varying" | "char" | "bpchar" => true,
                "numeric" | "decimal" => {
                    let t = input.trim();
                    !t.is_empty()
                        && t.chars()
                            .all(|c| c.is_ascii_digit() || c == '.' || c == '-' || c == '+' || c == 'e' || c == 'E')
                }
                _ => true, // Unknown type — best-effort.
            };
            Ok(Value::Bool(ok))
        }
        // pg_input_error_info(text, type_name) returns error text
        // if invalid; NULL if valid. SPG returns NULL always for
        // now (real error surfaces after v7.38 type-cast overhaul).
        "pg_input_error_info" | "pg_input_error_message" => Ok(Value::Null),
        // v7.37.17 (17.6 siblings) — PG 15+ unicode_version() and
        // icu_unicode_version(). Return the Unicode version Rust's
        // std char tables track — matches what unistr / normalize
        // / lower / upper end up computing against.
        "unicode_version" | "icu_unicode_version" => {
            // Rust's std::char is at Unicode 15.0 as of Rust 1.85+;
            // pin to that so callers get a real answer. Real
            // introspection thread with libicu when ICU support
            // lands.
            Ok(Value::text::<String>("15.0".into()))
        }
        // pg_char_to_encoding / pg_encoding_max_length — the
        // encoding introspection pair. pg_encoding_max_length
        // returns the max bytes for a codepoint under the encoding
        // (4 for UTF-8).
        "pg_encoding_max_length" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("pg_encoding_max_length"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.39 (round 520) — this answered 4 for every id, under a
                // comment reading "SPG only speaks UTF8". Speaking one
                // encoding is not a reason to MISREPORT the others: the
                // question is how wide a character is in the named encoding,
                // and PG answers 1 for SQL_ASCII and the LATIN/WIN family, 3
                // for the EUC ones, 4 for UTF8 and EUC_TW, and NULL for an id
                // that names no encoding. Measured off PG18 across 0..34.
                Value::Int(_) | Value::BigInt(_) => {
                    let n = match &args[0] {
                        Value::Int(v) => i64::from(*v),
                        Value::BigInt(v) => *v,
                        _ => unreachable!(),
                    };
                    Ok(match n {
                        0 | 8..=34 => Value::Int(1),
                        1..=3 | 5 => Value::Int(3),
                        4 | 6 | 7 => Value::Int(4),
                        _ => Value::Null,
                    })
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "pg_encoding_max_length() needs int encoding id, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // pg_get_multixact_members(oid) — returns a set; scalar
        // surface NULL. pg_xact_commit_timestamp already handled.
        "pg_get_multixact_members" => Ok(Value::Null),
        // v7.37.17 (17.6 siblings) — PG 16+ unistr(text) processes
        // Unicode escape sequences in the input. Recognizes:
        //   \\        → literal backslash
        //   \XXXX     → hex codepoint (4 hex digits)
        //   \+XXXXXX  → hex codepoint (6 hex digits)
        //   \uXXXX    → hex codepoint (4 hex digits, alt syntax)
        //   \UXXXXXXXX → hex codepoint (8 hex digits, alt syntax)
        "unistr" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("unistr"), types: arg_type_list(args) });
            }
            let s: alloc::string::String = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "unistr(): needs text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let chars: alloc::vec::Vec<char> = s.chars().collect();
            let mut out = alloc::string::String::new();
            let mut i = 0usize;
            while i < chars.len() {
                let c = chars[i];
                if c != '\\' {
                    out.push(c);
                    i += 1;
                    continue;
                }
                // Backslash escape.
                if i + 1 >= chars.len() {
                    // Trailing backslash — error.
                    return Err(EvalError::TypeMismatch {
                        detail: "unistr(): trailing backslash".into(),
                    });
                }
                let next = chars[i + 1];
                if next == '\\' {
                    out.push('\\');
                    i += 2;
                    continue;
                }
                let (hex_len, start): (usize, usize) = if next == '+' {
                    (6, i + 2)
                } else if next == 'u' {
                    (4, i + 2)
                } else if next == 'U' {
                    (8, i + 2)
                } else if next.is_ascii_hexdigit() {
                    (4, i + 1)
                } else {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "unistr(): unrecognized escape \\{next}"
                        ),
                    });
                };
                if start + hex_len > chars.len() {
                    return Err(EvalError::TypeMismatch {
                        detail: "unistr(): short hex escape".into(),
                    });
                }
                let hex: alloc::string::String =
                    chars[start..start + hex_len].iter().collect();
                let code = u32::from_str_radix(&hex, 16).map_err(|_| {
                    EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "unistr(): invalid hex {hex:?}"
                        ),
                    }
                })?;
                let ch = char::from_u32(code).ok_or_else(|| EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "unistr(): {code:#x} is not a valid Unicode scalar"
                    ),
                })?;
                out.push(ch);
                i = start + hex_len;
            }
            Ok(Value::text(out))
        }
        // v7.37.17 (17.6 siblings) — PG 11+ starts_with(str, prefix)
        // — the `^@` operator's function form. Also ends_with which
        // PG doesn't ship but many drivers still emit against
        // Amazon RDS / CockroachDB compat.
        "starts_with" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("starts_with"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            match (&args[0], &args[1]) {
                (Value::Text(s), Value::Text(p)) => Ok(Value::Bool(s.starts_with(p.as_ref()))),
                (a, b) => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "starts_with() needs (text, text), got ({:?}, {:?})",
                        a.data_type(),
                        b.data_type()
                    ),
                }),
            }
        }
        "ends_with" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("ends_with"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            match (&args[0], &args[1]) {
                (Value::Text(s), Value::Text(p)) => Ok(Value::Bool(s.ends_with(p.as_ref()))),
                (a, b) => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "ends_with() needs (text, text), got ({:?}, {:?})",
                        a.data_type(),
                        b.data_type()
                    ),
                }),
            }
        }
        // string_agg is aggregate, handled elsewhere. text_starts_with
        // is a PG internal alias for starts_with.
        "text_starts_with" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("text_starts_with"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            match (&args[0], &args[1]) {
                (Value::Text(s), Value::Text(p)) => Ok(Value::Bool(s.starts_with(p.as_ref()))),
                _ => Err(EvalError::TypeMismatch {
                    detail: "text_starts_with(): both args must be text".into(),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — PG 9.6+ `parse_ident(qualname
        // [, strict_mode])` splits a qualified identifier
        // 'schema.table' into a text array ['schema', 'table'].
        // Handles double-quoted parts (preserving embedded dots +
        // case) and PG's rule that a trailing garbage tail is
        // rejected in strict mode (default true).
        "parse_ident" => {
            if args.is_empty() || args.len() > 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("parse_ident"), types: arg_type_list(args) });
            }
            let s: alloc::string::String = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "parse_ident(): needs text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let strict = if args.len() == 2 {
                match &args[1] {
                    Value::Null => true,
                    Value::Bool(b) => *b,
                    _ => {
                        return Err(EvalError::TypeMismatch {
                            detail: "parse_ident(): strict flag must be bool".into(),
                        });
                    }
                }
            } else {
                true
            };
            let mut out: alloc::vec::Vec<Option<alloc::string::String>> =
                alloc::vec::Vec::new();
            let bytes: alloc::vec::Vec<char> = s.chars().collect();
            let mut i = 0usize;
            while i < bytes.len() {
                while i < bytes.len() && bytes[i].is_whitespace() {
                    i += 1;
                }
                if i >= bytes.len() {
                    break;
                }
                if bytes[i] == '"' {
                    // Quoted identifier: preserve as-is between
                    // matching quotes; "" is an escaped quote.
                    i += 1;
                    let mut piece = alloc::string::String::new();
                    while i < bytes.len() {
                        if bytes[i] == '"' {
                            if i + 1 < bytes.len() && bytes[i + 1] == '"' {
                                piece.push('"');
                                i += 2;
                            } else {
                                i += 1;
                                break;
                            }
                        } else {
                            piece.push(bytes[i]);
                            i += 1;
                        }
                    }
                    out.push(Some(piece));
                } else if bytes[i].is_alphabetic() || bytes[i] == '_' {
                    let mut piece = alloc::string::String::new();
                    while i < bytes.len()
                        && (bytes[i].is_alphanumeric() || bytes[i] == '_' || bytes[i] == '$')
                    {
                        // Downcase per PG's default lower-fold.
                        for c in bytes[i].to_lowercase() {
                            piece.push(c);
                        }
                        i += 1;
                    }
                    out.push(Some(piece));
                } else {
                    // Garbage char — PG's single wording for every
                    // parse_ident failure.
                    if strict {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "string is not a valid identifier: {s:?}"
                            ),
                        });
                    }
                    break;
                }
                // Look for a separator.
                while i < bytes.len() && bytes[i].is_whitespace() {
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == '.' {
                    i += 1;
                    // v7.39 (read01 misc.c) — a trailing dot with nothing
                    // after it is invalid ('a.b.').
                    let mut j = i;
                    while j < bytes.len() && bytes[j].is_whitespace() {
                        j += 1;
                    }
                    if j >= bytes.len() {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "string is not a valid identifier: {s:?}"
                            ),
                        });
                    }
                } else if strict && i < bytes.len() {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "string is not a valid identifier: {s:?}"
                        ),
                    });
                }
            }
            Ok(Value::TextArray(out))
        }
        // v7.37.17 (17.6 siblings) — PG's `pg_size_bytes(text)`
        // parses a human-readable size string ("2MB", "1.5 GB",
        // "512 kB") into a BigInt byte count. Inverse of
        // pg_size_pretty. Matches PG's unit table:
        //   bytes / B         → 1
        //   kB                → 1024
        //   MB                → 1024^2
        //   GB                → 1024^3
        //   TB                → 1024^4
        //   PB                → 1024^5
        // No unit → bytes.
        "pg_size_bytes" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("pg_size_bytes"), types: arg_type_list(args) });
            }
            let raw: alloc::string::String = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "pg_size_bytes() needs text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(EvalError::TypeMismatch {
                    detail: "pg_size_bytes(): empty input".into(),
                });
            }
            // Split into numeric prefix + unit suffix. The unit is
            // whatever trailing alphabetic run is at the end.
            let split_at = trimmed.trim_end().rfind(|c: char| {
                c.is_ascii_digit() || c == '.' || c == '-' || c == '+'
            });
            let (num_str, unit_raw) = match split_at {
                Some(i) => trimmed.split_at(i + 1),
                None => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "invalid size: \"{trimmed}\""
                        ),
                    });
                }
            };
            let num: f64 = num_str.trim().parse().map_err(|_| {
                EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "invalid size: \"{num_str}\""
                    ),
                }
            })?;
            let unit = unit_raw.trim().to_ascii_lowercase();
            let mul: i64 = match unit.as_str() {
                "" | "bytes" | "byte" | "b" => 1,
                "kb" | "kib" => 1024,
                "mb" | "mib" => 1024_i64.pow(2),
                "gb" | "gib" => 1024_i64.pow(3),
                "tb" | "tib" => 1024_i64.pow(4),
                "pb" | "pib" => 1024_i64.pow(5),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "pg_size_bytes(): unknown unit {other:?}"
                        ),
                    });
                }
            };
            let bytes = (num * mul as f64).round() as i64;
            Ok(Value::BigInt(bytes))
        }
        // v7.37.17 (17.6 siblings) — PG's `to_timestamp(double)`
        // converts a Unix epoch (seconds since 1970-01-01 UTC) to a
        // `timestamp with time zone`. SPG uses micros-since-epoch
        // internally, so this is just a scale-and-round.
        // to_date(text, fmt) — format-template date parsing.
        // Tokens: YYYY YY MM DD MON MONTH + literal separators.
        "to_date" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("to_date"), types: arg_type_list(args) });
            }
            let (input, fmt) = match (&args[0], &args[1]) {
                (Value::Null, _) | (_, Value::Null) => return Ok(Value::Null),
                (Value::Text(i), Value::Text(f)) => (i.as_ref(), f.as_ref()),
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "to_date() takes 2 TEXT args".into(),
                    });
                }
            };
            let (y, m, d, ..) = parse_by_format(input, fmt).map_err(|e| {
                EvalError::TypeMismatch {
                    detail: alloc::format!("to_date(): {e}"),
                }
            })?;
            Ok(Value::Date(super::days_from_civil(y, m, d)))
        }
        "to_timestamp" => {
            // 2-arg form: to_timestamp(text, fmt) — format parsing.
            if args.len() == 2 {
                let (input, fmt) = match (&args[0], &args[1]) {
                    (Value::Null, _) | (_, Value::Null) => {
                        return Ok(Value::Null);
                    }
                    (Value::Text(i), Value::Text(f)) => {
                        (i.as_ref(), f.as_ref())
                    }
                    _ => {
                        return Err(EvalError::TypeMismatch {
                            detail:
                                "to_timestamp(text, fmt) takes 2 TEXT args"
                                    .into(),
                        });
                    }
                };
                let (y, m, d, h, mi, s, us) = parse_by_format(input, fmt)
                    .map_err(|e| EvalError::TypeMismatch {
                        detail: alloc::format!("to_timestamp(): {e}"),
                    })?;
                let days = i64::from(super::days_from_civil(y, m, d));
                let micros = days * 86_400_000_000
                    + i64::from(h) * 3_600_000_000
                    + i64::from(mi) * 60_000_000
                    + i64::from(s) * 1_000_000
                    + i64::from(us);
                // v7.39 (read01 formatting.c) — to_timestamp returns
                // timestamptz: the parsed wall time is a reading in the
                // SESSION zone, converted to the UTC instant here (PG's
                // DetermineTimeZoneOffset step).
                let utc = ctx
                    .session_gucs
                    .and_then(|g| g.get("timezone"))
                    .and_then(|z| ctx.zone_local_to_utc(z, micros))
                    .unwrap_or(micros);
                return Ok(Value::Timestamp(utc));
            }
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("to_timestamp"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Int(n) => Ok(Value::Timestamp(
                    i64::from(*n).saturating_mul(1_000_000),
                )),
                Value::BigInt(n) => Ok(Value::Timestamp(
                    n.saturating_mul(1_000_000),
                )),
                Value::SmallInt(n) => Ok(Value::Timestamp(
                    i64::from(*n).saturating_mul(1_000_000),
                )),
                Value::Float(f) => {
                    let us = (*f * 1_000_000.0).round() as i64;
                    Ok(Value::Timestamp(us))
                }
                Value::Numeric { scaled, scale, .. } => {
                    // scaled / 10^scale = seconds. Multiply by 1e6.
                    let ten_pow = 10i128.pow(*scale as u32);
                    let us_i128 = *scaled * 1_000_000 / ten_pow;
                    let us = i64::try_from(us_i128).unwrap_or(i64::MAX);
                    Ok(Value::Timestamp(us))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "to_timestamp(): needs numeric epoch, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.17.0 Phase 3.P0-29 — MySQL time aliases. WordPress,
        // Laravel, mysql-connector-python emit these constantly.
        // `unix_timestamp()` (bare) is folded by clock_replacement_for
        // into a BigInt literal — this arm only handles the 1-arg
        // form (TIMESTAMP / DATE → epoch seconds).
        "date_format" => date_format_mysql(args),
        // v7.37.17 (17.6 siblings) — inverse/companion of
        // date_format.
        "str_to_date" => super::datetime::str_to_date_mysql(args),
        "time_format" => super::datetime::time_format_mysql(args),
        "timestampadd" => super::datetime::timestampadd_mysql(args),
        "timestampdiff" => super::datetime::timestampdiff_mysql(args),
        "get_format" => super::datetime::get_format_mysql(args),
        "convert_tz" => super::datetime::convert_tz_mysql(args),
        // PG timezone(zone, ts) — the function form of AT TIME ZONE.
        "timezone" => super::datetime::timezone_pg(args, ctx),
        "unix_timestamp" => unix_timestamp_of(args),
        "from_unixtime" => from_unixtime(args),
        // v7.17.0 Phase 3.8 — PG `format(fmt, args…)` sprintf-style.
        // Conversion specifiers: `%s` (literal string from arg),
        // `%I` (quoted identifier), `%L` (quoted SQL literal),
        // `%%` (literal `%`). `%n$X` argument-position prefix
        // (1-based). NULL arg → empty string for %s; NULL for %I
        // is an error in PG; NULL for %L renders as the SQL
        // literal `NULL`. Args missing for a position → error.
        // format() serves two dialects: PG's printf-style form takes
        // a text format string first; MySQL's FORMAT(X, D) takes a
        // number first (round to D decimals + comma thousands
        // separators). Disambiguate on the first arg's type — PG's
        // form can never start with a number.
        "format"
            if args.len() == 2
                && matches!(
                    args[0],
                    Value::Int(_)
                        | Value::SmallInt(_)
                        | Value::BigInt(_)
                        | Value::Float(_)
                        | Value::Numeric { .. }
                ) =>
        {
            let x = match &args[0] {
                Value::Int(n) => f64::from(*n),
                Value::SmallInt(n) => f64::from(*n),
                Value::BigInt(n) => *n as f64,
                Value::Float(f) => *f,
                Value::Numeric { scaled, scale, .. } => {
                    (*scaled as f64) / libm::pow(10.0, f64::from(*scale))
                }
                _ => unreachable!(),
            };
            let d = match &args[1] {
                Value::Null => return Ok(Value::Null),
                Value::Int(n) => (*n).clamp(0, 30) as usize,
                Value::SmallInt(n) => i32::from(*n).clamp(0, 30) as usize,
                Value::BigInt(n) => (*n).clamp(0, 30) as usize,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!(
                            "format() decimals must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            // v7.39 (round 399) — MariaDB FORMAT rounds half AWAY from zero
            // (`FORMAT(2.5,0)` is 3, `FORMAT(0.5,0)` is 1); Rust's `{:.d$}`
            // rounds half to EVEN (2, 0). Round the scaled integer with
            // half-away and lay out the decimal point from it, so no second
            // (banker's) rounding happens.
            #[allow(clippy::cast_possible_truncation)]
            let factor = libm::pow(10.0, d as f64);
            let scaled = super::math::f64_round_half_away(x * factor);
            let neg_num = scaled < 0.0;
            // `scaled` is integer-valued; render it without a fraction.
            let mut digits_all = alloc::format!("{:.0}", scaled.abs());
            while digits_all.len() <= d {
                digits_all.insert(0, '0');
            }
            let split = digits_all.len() - d;
            let owned_int = digits_all[..split].to_string();
            let frac_owned = if d > 0 {
                Some(digits_all[split..].to_string())
            } else {
                None
            };
            let sign = if neg_num && digits_all.chars().any(|c| c != '0') {
                "-"
            } else {
                ""
            };
            let digits = owned_int.as_str();
            let frac_part = frac_owned.as_deref();
            let mut grouped = alloc::string::String::new();
            for (i, c) in digits.chars().enumerate() {
                if i > 0 && (digits.len() - i).is_multiple_of(3) {
                    grouped.push(',');
                }
                grouped.push(c);
            }
            let out = match frac_part {
                Some(f) => alloc::format!("{sign}{grouped}.{f}"),
                None => alloc::format!("{sign}{grouped}"),
            };
            Ok(Value::text(out))
        }
        "format" => format_string(args, &ctx.render_style),
        // v7.37.17 (17.6 siblings) — MySQL NAME_CONST(name, value)
        // returns the value; the name only labels the output column
        // in MySQL (mysqlbinlog emits these).
        "name_const" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("name_const"), types: arg_type_list(args) });
            }
            Ok(args[1].clone().into_owned())
        }
        // PG `concat(args...)` — variadic; coerces every arg to
        // its text representation; NULL arguments are silently
        // skipped (the canonical PG semantic — `concat()` is the
        // NULL-tolerant counterpart to the `||` operator which
        // propagates NULL).
        //
        // Reference:
        //   https://www.postgresql.org/docs/current/functions-string.html
        //   "Concatenates the text representations of all the
        //   arguments. NULL arguments are ignored."
        //
        // Edge cases:
        //   * `concat()` (no args) → ''
        //   * Every arg NULL → '' (NEVER returns NULL — distinct
        //     from `||` and from `array_agg`)
        //   * Bool → PG single-char form 't' / 'f'
        //   * SmallInt / Int / BigInt / Float / Numeric / Date /
        //     Timestamp / Json / Bytes → their canonical text
        //     rendering (shared with `format()`'s %s specifier
        //     via `value_to_format_text`).
        "concat" => {
            // v7.39 (round 374) — MySQL's CONCAT returns NULL if ANY
            // argument is NULL (measured: `CONCAT('a', NULL, 'b')` is
            // NULL on MariaDB 11), unlike PG's CONCAT which skips NULLs.
            // CONCAT_WS keeps skipping them in both dialects.
            if ctx.mysql_dialect && args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            // v7.39 (round 612) — sized once, and a text argument is pushed
            // straight in rather than rendered into an owned copy first.
            let mut out = String::with_capacity(concat_capacity_hint(args));
            for v in args {
                if matches!(v, Value::Null) {
                    continue;
                }
                out.push_str(&super::strings::value_to_format_text_styled_ref(
                    v,
                    &ctx.render_style,
                ));
            }
            Ok(Value::text(out))
        }
        // Bare ROW(a, b, …) constructor rendered as PG record text:
        // fields comma-joined inside parens, NULL as empty, fields
        // containing special characters double-quoted with `"`→`""`
        // and `\`→`\\` escapes. (Comparison forms never reach here —
        // the parser expands them fieldwise at parse time.)
        // v7.38 (read01, T9) — a `row(...)` constructor builds a first-class
        // composite value (fields `f1..fN`), so row_to_json / to_json can emit
        // a JSON object and the text form renders as `(a,b)`.
        "row" => {
            let fields = args
                .iter()
                .enumerate()
                .map(|(i, v)| (alloc::format!("f{}", i + 1), v.clone().into_owned()))
                .collect();
            Ok(Value::Composite(fields))
        }
        // PG `concat_ws(sep, val1 [, val2 ...])` — like concat but
        // with a separator inserted between each pair of NON-NULL
        // arguments. Critical semantic subtleties:
        //   * NULL separator → NULL result (the sep position is
        //     mandatory and poison-prone; this is the ONLY way
        //     concat_ws can return NULL).
        //   * NULL data args silently SKIPPED — the separator is
        //     NOT inserted around them. `concat_ws(',', 'a', NULL,
        //     'b')` → `'a,b'`, not `'a,,b'`.
        //   * Empty-string data args are KEPT (separator placed
        //     around them). `concat_ws(',', 'a', '', 'b')` →
        //     `'a,,b'`. Distinction with NULL matters for code
        //     like `concat_ws(', ', first_name, middle_name,
        //     last_name)`.
        //   * 0 args → arity error (sep is mandatory).
        //   * Only sep (no data) → '' (NOT NULL — distinct from
        //     the all-NULL data case which also returns '').
        //
        // Reference:
        //   https://www.postgresql.org/docs/current/functions-string.html
        // PG `trim` / `ltrim` / `rtrim` / `btrim`.
        //
        // Semantic anchors (PG-canonical):
        //   * Default chars set is the ASCII SPACE only (NOT the
        //     POSIX whitespace class — tab / newline / form-feed
        //     stay put unless explicitly listed in `chars`).
        //   * `chars` arg is a UTF-8 codepoint SET — any char in
        //     the set is stripped, not the substring.
        //   * `trim(s)` == `btrim(s)` == strip both ends.
        //   * `ltrim(s, c)` / `rtrim(s, c)` strip only the named
        //     side; inner occurrences are preserved.
        //   * NULL on EITHER arg → NULL result.
        //   * Non-text input is coerced via `value_to_format_text`
        //     so trim(42) returns '42'.
        //
        // Reference:
        //   https://www.postgresql.org/docs/current/functions-string.html
        // PG `replace(string, from, to)` — substring substitution
        // for every (non-overlapping, greedy left-to-right)
        // occurrence. Empty `from` passes input through unchanged
        // (PG behavior — avoids infinite loop). Inserted text is
        // NOT re-scanned for new matches (so `replace('a', 'a',
        // 'aa')` terminates at `'aa'`, not blows up). NULL on any
        // arg poisons.
        // PG `split_part(string, delimiter, n)` — split on delim,
        // return the n-th field (1-indexed). Negative n counts
        // from the end (PG 14+). Out-of-range n → '' (NOT NULL).
        // n = 0 → error. Empty delimiter → error. NULL on any
        // arg → NULL.
        // PG `repeat(string, n)` — duplicate the input N times.
        // n=0 → ''; n<0 → '' (PG does NOT error on negative);
        // NULL on any arg → NULL.
        // PG `lpad(string, length [, fill])` / `rpad(...)`.
        // length is the target CODEPOINT count. Truncation when
        // input longer (lpad keeps the LEFT side, rpad keeps
        // LEFT too — both wait truncate from the right side per
        // PG-verified behavior). Padding when shorter, using
        // `fill` (default SPACE) cycling for multi-char fills.
        // length<=0 → ''. Empty fill + needs padding → returns
        // input verbatim (potentially truncated). NULL on any
        // arg → NULL.
        // PG `strpos(string, substring)` — same as position()
        // but with reversed arg order. PG convention is
        // strpos(haystack, needle); position(needle, haystack).
        // Both are 1-indexed; 0 = not found; codepoint-counted.
        // PG `left(string, n)` / `right(string, n)` — head/tail
        // substring helpers. Negative n means "all but last/first
        // |n| chars" — slice from the OPPOSITE side. n=0 → ''.
        // Codepoint-counted. NULL on any arg → NULL.
        // PG `floor(x)` — largest integer <= x.
        //   * Negative floats floor TOWARD -infinity, NOT toward 0.
        //   * Integer types passthrough unchanged.
        //   * NULL → NULL.
        // PG `ceil(x)` / `ceiling(x)` — smallest integer >= x.
        //   * Negative floats round TOWARD zero (toward +inf):
        //     ceil(-1.5) → -1, NOT -2.
        //   * Integer types passthrough unchanged.
        //   * NULL → NULL.
        // PG `round(x)` / `round(x, scale)` — half-away-from-zero
        // rounding (NUMERIC semantic).
        //   * round(0.5) → 1; round(-0.5) → -1; round(2.5) → 3.
        //   * Two-arg form rounds to N decimal places (n>0) or to
        //     nearest 10^|n| (n<0).
        //   * Integer types passthrough unchanged.
        //   * NULL on any arg → NULL.
        // PG `trunc(x)` / `trunc(x, scale)` — truncate TOWARD zero.
        //   * Distinct from floor() which rounds toward -inf:
        //     trunc(-1.7)→-1; floor(-1.7)→-2.
        //   * Distinct from round() which rounds half-away:
        //     trunc(1.5)→1; round(1.5)→2.
        //   * Two-arg form truncates to N decimal places (or 10^|n|
        //     for negative n).
        //   * Integer types passthrough unchanged.
        //   * NULL on any arg → NULL.
        // PG `nullif(a, b)` — returns NULL if a = b, else a.
        // Canonical use cases:
        //   * Divide-by-zero protection: `x / nullif(y, 0)`
        //   * Empty-string normalisation: `nullif(field, '')`
        // Edge: nullif(NULL, NULL) returns NULL. nullif(NULL, x)
        // returns NULL. nullif(x, NULL) returns x (since NULL is
        // not == to anything per IS DISTINCT FROM semantic, x ≠ NULL).
        // PG `greatest(...)` / `least(...)` — variadic max/min.
        // NULL args silently skipped (PG-canonical). All-NULL → NULL.
        // Cross-type widening for numeric comparisons.
        // PG `mod(y, x)` — modulo. Result sign follows dividend.
        //   * mod(7, 3) = 1
        //   * mod(-7, 3) = -1
        //   * mod(7, -3) = 1
        //   * mod(-7, -3) = -1
        // Division by zero → error. NULL on any arg → NULL.
        // PG `power(x, y)` / `pow(x, y)` — x^y.
        // Integer exponent → exact via repeated multiplication
        // (no precision loss). Fractional exponent → exp(y*ln(x))
        // via the no_std exp/ln series helpers.
        // x=0 with negative y → error (1/0). NULL → NULL.
        // PG `sqrt(x)` — square root. Negative input → error.
        // PG `sign(x)` — -1 / 0 / 1.
        // PG `random()` — uniform float in [0, 1). Per-row /
        // per-call: each evaluation returns a different value
        // even within the same statement. Backed by a xorshift64*
        // PRNG with a process-static seed; not cryptographically
        // secure (use a cryptographic source for security tokens).
        // v7.39 (round 510) — PG18 added `random(min, max)`, drawing
        // uniformly from a CLOSED range and answering in the operands' own
        // type: integer, bigint or numeric. Only the zero-argument form
        // existed here, so the two-argument spelling — the one an
        // application reaches for — was "random() takes 0 args, got 2".
        "random" if args.len() == 2 => random_in_range(&args[0], &args[1]),
        "random" => {
            if !args.is_empty() {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("random"), types: arg_type_list(args) });
            }
            Ok(Value::Float(prng_next_f64()))
        }
        // v7.38 (read01 U15) — internal per-row draw for `TABLESAMPLE …
        // REPEATABLE(seed)`. Uses the scan-local sampler cell in the eval
        // context (seeded lazily from the literal seed on the first draw),
        // so the sequence is deterministic and isolated from the global
        // `random()` PRNG. Never surfaced to SQL directly — the parser
        // synthesises `__tsm_fract(seed) < prob/100` for a REPEATABLE
        // sample.
        "__tsm_fract" => {
            let Some(cell) = ctx.sample_rng else {
                // Reached only when a REPEATABLE sample sits on a FROM item
                // that isn't a direct single-table scan (e.g. a JOIN or
                // derived-table primary), whose filter runs without a
                // sampler cell. Honest, clear message rather than a silent
                // wrong sample.
                return Err(EvalError::TypeMismatch {
                    detail: "TABLESAMPLE REPEATABLE is supported on a direct table scan; \
                             a joined / derived-table sample is not deterministic yet"
                        .into(),
                });
            };
            #[allow(clippy::cast_precision_loss)]
            let mut state = match cell.get() {
                Some(s) => s,
                None => {
                    // Seed lazily from the REPEATABLE literal; splitmix64 the
                    // float bits to a well-diffused nonzero xorshift state.
                    let seed_f = match args.first() {
                        Some(Value::Float(x)) => *x,
                        Some(Value::Int(n)) => f64::from(*n),
                        Some(Value::BigInt(n)) => *n as f64,
                        Some(Value::SmallInt(n)) => f64::from(*n),
                        _ => 0.0,
                    };
                    let mut z = seed_f.to_bits().wrapping_add(0x9E37_79B9_7F4A_7C15);
                    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                    z ^= z >> 31;
                    if z == 0 { 0x2545_F491_4F6C_DD1D } else { z }
                }
            };
            // xorshift64* step.
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            cell.set(Some(state));
            #[allow(clippy::cast_precision_loss)]
            let fract = ((state.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64)
                / ((1u64 << 53) as f64);
            Ok(Value::Float(fract))
        }
        // MySQL rand([seed]) — same [0,1) uniform; the optional
        // seed reseeds the PRNG first (repeatable series).
        "rand" => {
            match args.first() {
                None => Ok(Value::Float(prng_next_f64())),
                Some(Value::Null) => Ok(Value::Float(prng_next_f64())),
                Some(Value::Int(n)) => {
                    super::math::prng_seed(f64::from(*n));
                    Ok(Value::Float(prng_next_f64()))
                }
                Some(Value::BigInt(n)) => {
                    super::math::prng_seed(*n as f64);
                    Ok(Value::Float(prng_next_f64()))
                }
                Some(Value::SmallInt(n)) => {
                    super::math::prng_seed(f64::from(*n));
                    Ok(Value::Float(prng_next_f64()))
                }
                Some(other) => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "rand() seed must be integer, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // MySQL session/utility probes. connection_id — SPG
        // embedded has exactly one logical connection; sleep —
        // no-op returning 0 like pg_sleep's shape; benchmark —
        // returns 0 without looping (the timing side-channel is
        // meaningless in-process); found_rows / row_count /
        // last_insert_id — session counters queue with the MySQL
        // wire epic, 0/-1 keep clients moving.
        // v7.39 (round 317, V36) — the REAL calling-connection id, off
        // the same host slot `pg_backend_pid()` reads, so a MySQL client
        // gets its own id (and `SHOW PROCESSLIST` can be joined against
        // it) instead of the constant 1 every connection used to see.
        // Embedded (no host slot) keeps 1: one logical connection.
        "connection_id" => Ok(Value::BigInt(
            ctx.backend_pid_fn.map_or(1, |f| i64::from(f())),
        )),
        "sleep" | "benchmark" => Ok(Value::Int(0)),
        // v7.39 (round 347, M2) — LAST_INSERT_ID() answers the session's
        // real value. It was hard-coded 0, so a client that inserted a row
        // and then used the id as the parent key for the next insert wrote
        // a 0 — silently, since 0 is a legal integer.
        // One argument SETS it and returns it, which is MySQL's own way of
        // stashing a value in the session (measured: LAST_INSERT_ID(42)
        // answers 42 and every later bare call answers 42 too).
        "last_insert_id" => {
            let Some(engine) = ctx.engine else {
                return Ok(Value::BigInt(0));
            };
            match args.first() {
                None => Ok(Value::BigInt(
                    engine.sess().last_insert_id.load(core::sync::atomic::Ordering::Relaxed),
                )),
                Some(Value::Null) => Ok(Value::Null),
                Some(v) => {
                    let n = match v {
                        Value::SmallInt(n) => i64::from(*n),
                        Value::Int(n) => i64::from(*n),
                        Value::BigInt(n) => *n,
                        _ => 0,
                    };
                    engine
                        .sess().last_insert_id
                        .store(n, core::sync::atomic::Ordering::Relaxed);
                    Ok(Value::BigInt(n))
                }
            }
        }
        "found_rows" => Ok(Value::BigInt(0)),
        // v7.39 (round 426) — MySQL's ROW_COUNT(): how many rows the LAST
        // statement changed. The statement driver stamps it per session
        // (see `execute_in_with_cancel`); -1 after a row-returning
        // statement, which is also why two calls in a row answer -1 the
        // second time — the first one's SELECT is itself the "last
        // statement". Without an engine (a bare expression evaluation)
        // there is no session to read, so the never-ran answer stands.
        "row_count" => Ok(Value::BigInt(
            ctx.engine.map_or(-1, |engine| engine.sess().row_count),
        )),
        // MySQL uuid_short() — 64-bit sequential-ish id off the
        // PRNG (uniqueness within a session, like MySQL's within-
        // server promise).
        "uuid_short" => Ok(Value::BigInt(
            (super::math::prng_next_u64() >> 1) as i64,
        )),
        // MySQL is_uuid(text) — validates the 36-char dashed or
        // 32-char bare hex form.
        // v7.37.17 (17.6 siblings) — MySQL INSERT(str, pos, len,
        // newstr): replaces the len-char window starting at 1-based
        // pos with newstr. pos out of range → original string; len
        // past the end → replace through the end. Char-based, so
        // multi-byte text is safe.
        "insert" => {
            if args.len() != 4 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("insert"), types: arg_type_list(args) });
            }
            if args.iter().any(|a| matches!(a, Value::Null)) {
                return Ok(Value::Null);
            }
            let (Value::Text(s), Value::Text(new)) = (&args[0], &args[3]) else {
                return Err(EvalError::TypeMismatch {
                    detail: "insert() str and newstr must be text".into(),
                });
            };
            let as_i64 = |v: &Value| -> Option<i64> {
                match v {
                    Value::Int(n) => Some(i64::from(*n)),
                    Value::SmallInt(n) => Some(i64::from(*n)),
                    Value::BigInt(n) => Some(*n),
                    _ => None,
                }
            };
            let (Some(pos), Some(len)) = (as_i64(&args[1]), as_i64(&args[2])) else {
                return Err(EvalError::TypeMismatch {
                    detail: "insert() pos and len must be integers".into(),
                });
            };
            let chars: alloc::vec::Vec<char> = s.chars().collect();
            let n = chars.len() as i64;
            if pos < 1 || pos > n {
                return Ok(Value::text(s.to_string()));
            }
            let start = (pos - 1) as usize;
            let end = if len < 0 {
                chars.len()
            } else {
                ((pos - 1).saturating_add(len).min(n)) as usize
            };
            let mut out = alloc::string::String::new();
            out.extend(&chars[..start]);
            out.push_str(new);
            out.extend(&chars[end..]);
            Ok(Value::text(out))
        }
        "is_uuid" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("is_uuid"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Uuid(_) => Ok(Value::Bool(true)),
                Value::Text(s) => {
                    let t = s.trim();
                    let hex_only: alloc::string::String =
                        t.chars().filter(|c| *c != '-').collect();
                    let valid = hex_only.len() == 32
                        && hex_only.chars().all(|c| c.is_ascii_hexdigit())
                        && (t.len() == 32
                            || (t.len() == 36
                                && t.as_bytes()[8] == b'-'
                                && t.as_bytes()[13] == b'-'
                                && t.as_bytes()[18] == b'-'
                                && t.as_bytes()[23] == b'-'));
                    Ok(Value::Bool(valid))
                }
                _ => Ok(Value::Bool(false)),
            }
        }
        // v7.37.17 (17.6 siblings) — trig family via libm. Real
        // sin/cos/tan/asin/acos/atan/atan2/sinh/cosh/tanh + arch
        // hyperbolic variants. All accept f64; NULL passthrough.
        "sin" | "cos" | "tan" | "asin" | "acos" | "atan"
        | "sinh" | "cosh" | "tanh" | "asinh" | "acosh" | "atanh" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let x: f64 = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Float(f) => *f,
                Value::Int(n) => f64::from(*n),
                Value::SmallInt(n) => f64::from(*n),
                Value::BigInt(n) => *n as f64,
                // PG accepts numeric via the implicit numeric→float8 cast
                // (all these take double precision).
                Value::Numeric { scaled, scale, .. } => {
                    (*scaled as f64) / f64_powi(10.0, i32::from(*scale))
                }
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "{name}() needs numeric, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let r = match name {
                "sin" => libm::sin(x),
                "cos" => libm::cos(x),
                "tan" => libm::tan(x),
                "asin" => libm::asin(x),
                "acos" => libm::acos(x),
                "atan" => libm::atan(x),
                // v7.39 (read01 round 79) — through the platform-libm shim, the
                // same C library PG calls. The `libm` crate is a ULP off PG on
                // e.g. cosh(1).
                "sinh" => super::math::f64_sinh(x),
                "cosh" => super::math::f64_cosh(x),
                "tanh" => super::math::f64_tanh(x),
                "asinh" => super::math::f64_asinh(x),
                "acosh" => super::math::f64_acosh(x),
                "atanh" => super::math::f64_atanh(x),
                _ => unreachable!(),
            };
            Ok(Value::Float(r))
        }
        // cot(x) — cotangent. PG builtin missing from the trig
        // batch above.
        "cot" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("cot"), types: arg_type_list(args) });
            }
            let x = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Float(f) => *f,
                Value::Int(n) => f64::from(*n),
                Value::SmallInt(n) => f64::from(*n),
                Value::BigInt(n) => *n as f64,
                Value::Numeric { scaled, scale, .. } => {
                    (*scaled as f64) / f64_powi(10.0, i32::from(*scale))
                }
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "cot() needs numeric, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            Ok(Value::Float(1.0 / libm::tan(x)))
        }
        // log2(x) — base-2 logarithm (not PG builtin but MySQL-compat
        // + common in analytics SQL).
        "log2" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("log2"), types: arg_type_list(args) });
            }
            let x = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Float(f) => *f,
                Value::Int(n) => f64::from(*n),
                Value::SmallInt(n) => f64::from(*n),
                Value::BigInt(n) => *n as f64,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "log2() needs numeric, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if x <= 0.0 {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "log2(): argument must be positive, got {x}"
                    ),
                });
            }
            Ok(Value::Float(libm::log2(x)))
        }
        // atan2(y, x) takes 2 args.
        "atan2" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("atan2"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            fn as_f64(v: &Value<'_>) -> Result<f64, EvalError> {
                match v {
                    Value::Float(f) => Ok(*f),
                    Value::Int(n) => Ok(f64::from(*n)),
                    Value::SmallInt(n) => Ok(f64::from(*n)),
                    Value::BigInt(n) => Ok(*n as f64),
                    Value::Numeric { scaled, scale, .. } => {
                        Ok((*scaled as f64) / f64_powi(10.0, i32::from(*scale)))
                    }
                    other => Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "atan2(): needs numeric, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                }
            }
            let y = as_f64(&args[0])?;
            let x = as_f64(&args[1])?;
            Ok(Value::Float(libm::atan2(y, x)))
        }
        // sind/cosd/tand/asind/acosd/atand — PG's degree-input trig
        // variants (multiply/divide by π/180).
        "sind" | "cosd" | "tand" | "cotd" | "asind" | "acosd" | "atand" | "atan2d" => {
            const D2R: f64 = core::f64::consts::PI / 180.0;
            const R2D: f64 = 180.0 / core::f64::consts::PI;
            if name == "atan2d" {
                if args.len() != 2 {
                    return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
                }
                if args.iter().any(|v| matches!(v, Value::Null)) {
                    return Ok(Value::Null);
                }
                fn as_f64(v: &Value<'_>) -> Result<f64, EvalError> {
                    match v {
                        Value::Float(f) => Ok(*f),
                        Value::Int(n) => Ok(f64::from(*n)),
                        Value::SmallInt(n) => Ok(f64::from(*n)),
                        Value::BigInt(n) => Ok(*n as f64),
                        Value::Numeric { scaled, scale, .. } => {
                            Ok((*scaled as f64) / f64_powi(10.0, i32::from(*scale)))
                        }
                        other => Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "atan2d(): needs numeric, got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        }),
                    }
                }
                let y = as_f64(&args[0])?;
                let x = as_f64(&args[1])?;
                return Ok(Value::Float(libm::atan2(y, x) * R2D));
            }
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let x: f64 = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Float(f) => *f,
                Value::Int(n) => f64::from(*n),
                Value::SmallInt(n) => f64::from(*n),
                Value::BigInt(n) => *n as f64,
                Value::Numeric { scaled, scale, .. } => {
                    (*scaled as f64) / f64_powi(10.0, i32::from(*scale))
                }
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "{name}() needs numeric, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            // v7.39 (read01 utils/adt, float.c) — PG's degree trig is
            // EXACT at the standard angles (sind(30) = 0.5, cosd(60) =
            // 0.5, tand(45) = 1): fold the angle into the first
            // quadrant by symmetry, then normalise by the COMPUTED
            // sin(30°) / one-minus-cos(60°) so the division cancels
            // the libm rounding at those points.
            fn sind_q1(x: f64) -> f64 {
                const D2R: f64 = core::f64::consts::PI / 180.0;
                if x <= 30.0 {
                    let sin30 = libm::sin(30.0 * D2R);
                    libm::sin(x * D2R) / sin30 / 2.0
                } else {
                    cosd_q1(90.0 - x)
                }
            }
            fn cosd_q1(x: f64) -> f64 {
                const D2R: f64 = core::f64::consts::PI / 180.0;
                if x <= 60.0 {
                    let one_minus_cos60 = 1.0 - libm::cos(60.0 * D2R);
                    1.0 - (1.0 - libm::cos(x * D2R)) / one_minus_cos60 / 2.0
                } else {
                    sind_q1(90.0 - x)
                }
            }
            fn sind_deg(x: f64) -> f64 {
                if !x.is_finite() {
                    return f64::NAN;
                }
                // Reduce to [0, 360).
                let x = x % 360.0;
                let x = if x < 0.0 { x + 360.0 } else { x };
                match x {
                    x if x <= 90.0 => sind_q1(x),
                    x if x <= 180.0 => sind_q1(180.0 - x),
                    x if x <= 270.0 => -sind_q1(x - 180.0),
                    x => -sind_q1(360.0 - x),
                }
            }
            fn cosd_deg(x: f64) -> f64 {
                if !x.is_finite() {
                    return f64::NAN;
                }
                let x = x % 360.0;
                let x = if x < 0.0 { x + 360.0 } else { x };
                match x {
                    x if x <= 90.0 => cosd_q1(x),
                    x if x <= 180.0 => -cosd_q1(180.0 - x),
                    x if x <= 270.0 => -cosd_q1(x - 180.0),
                    x => cosd_q1(360.0 - x),
                }
            }
            let r = match name {
                "sind" => sind_deg(x),
                "cosd" => cosd_deg(x),
                "tand" => {
                    let c = cosd_deg(x);
                    if c == 0.0 { f64::INFINITY * sind_deg(x).signum() } else { sind_deg(x) / c }
                }
                "cotd" => {
                    let s = sind_deg(x);
                    if s == 0.0 { f64::INFINITY * cosd_deg(x).signum() } else { cosd_deg(x) / s }
                }
                "asind" => {
                    // Exact at 0 / ±0.5 / ±1: below 0.5 scale by the
                    // computed asin(0.5) (30° anchor); above, come down
                    // from 90° via the computed acos(0.5) (60° anchor).
                    fn asind_pos(x: f64) -> f64 {
                        if x <= 0.5 {
                            libm::asin(x) / libm::asin(0.5) * 30.0
                        } else {
                            90.0 - libm::acos(x) / libm::acos(0.5) * 60.0
                        }
                    }
                    if x.is_nan() {
                        return Ok(Value::Float(f64::NAN));
                    }
                    if !(-1.0..=1.0).contains(&x) {
                        return Err(EvalError::TypeMismatch {
                            detail: "input is out of range".into(),
                        });
                    }
                    if x < 0.0 { -asind_pos(-x) } else { asind_pos(x) }
                }
                "acosd" => {
                    fn acosd_pos(x: f64) -> f64 {
                        if x <= 0.5 {
                            90.0 - libm::asin(x) / libm::asin(0.5) * 30.0
                        } else {
                            libm::acos(x) / libm::acos(0.5) * 60.0
                        }
                    }
                    if x.is_nan() {
                        return Ok(Value::Float(f64::NAN));
                    }
                    if !(-1.0..=1.0).contains(&x) {
                        return Err(EvalError::TypeMismatch {
                            detail: "input is out of range".into(),
                        });
                    }
                    if x < 0.0 { 180.0 - acosd_pos(-x) } else { acosd_pos(x) }
                }
                "atand" => libm::atan(x) / libm::atan(1.0) * 45.0,
                _ => unreachable!(),
            };
            Ok(Value::Float(r))
        }
        // v7.37.17 (17.6 siblings) — PG 14+ pg_wait_for_backend_termination
        // waits (up to timeout ms) for a specific backend to
        // terminate. SPG has no separate backends yet — the
        // function returns immediately with true. pgpool-II and
        // patroni emit this during failover coordination.
        "pg_wait_for_backend_termination" => Ok(Value::Bool(true)),
        // pg_isolation_test_session_is_blocked / pg_safe_snapshot_blocking_pids
        // — regress-test helpers used by PG's isolation tests. SPG
        // has no session-blocking model yet; return NULL / false.
        "pg_isolation_test_session_is_blocked" => Ok(Value::Bool(false)),
        "pg_safe_snapshot_blocking_pids" => Ok(Value::Null),
        // pg_stat_get_backend_activity_started_at etc — variants of
        // the activity_start probe (alt spellings by tooling).
        "pg_stat_get_backend_activity_started_at" => Ok(Value::Null),
        // pg_terminate_backend can take (int, int) too (PG 14+
        // with timeout arg). Original arm handles the 1-arg form.
        "pg_terminate_backend_with_timeout" => Ok(Value::Bool(true)),
        // v7.37.17 (17.6 siblings) — PG 17+ overload `random(min, max)`
        // returns a random value in [min, max]. Both int and numeric
        // widths are common. Also supports random_int(min, max) alias.
        "random_int" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("random_int"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let (lo, hi): (i64, i64) = match (&args[0], &args[1]) {
                (Value::Int(a), Value::Int(b)) => (i64::from(*a), i64::from(*b)),
                (Value::BigInt(a), Value::BigInt(b)) => (*a, *b),
                (Value::SmallInt(a), Value::SmallInt(b)) => {
                    (i64::from(*a), i64::from(*b))
                }
                (a, b)
                    if matches!(
                        a,
                        Value::Int(_) | Value::BigInt(_) | Value::SmallInt(_)
                    ) && matches!(
                        b,
                        Value::Int(_) | Value::BigInt(_) | Value::SmallInt(_)
                    ) =>
                {
                    // Mixed-width — widen both to i64.
                    let l = match a {
                        Value::Int(n) => i64::from(*n),
                        Value::BigInt(n) => *n,
                        Value::SmallInt(n) => i64::from(*n),
                        _ => unreachable!(),
                    };
                    let h = match b {
                        Value::Int(n) => i64::from(*n),
                        Value::BigInt(n) => *n,
                        Value::SmallInt(n) => i64::from(*n),
                        _ => unreachable!(),
                    };
                    (l, h)
                }
                (a, b) => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "random_int() needs integer args, got ({:?}, {:?})",
                            a.data_type(),
                            b.data_type()
                        ),
                    });
                }
            };
            if lo > hi {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "random_int(): min ({lo}) > max ({hi})"
                    ),
                });
            }
            let range = (hi - lo + 1) as u64;
            let r = super::math::prng_next_u64() % range;
            Ok(Value::BigInt(lo + r as i64))
        }
        // v7.37.17 (17.6 siblings) — setseed(f) reseeds the PRNG.
        // f ∈ [-1, 1] is enforced with PG's sentence (round 771 —
        // the old note claimed SPG allowed the full f64 range; it
        // refuses, measured). Returns void (NULL).
        "setseed" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("setseed"), types: arg_type_list(args) });
            }
            let seed = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Float(f) => *f,
                Value::Int(n) => f64::from(*n),
                Value::SmallInt(n) => f64::from(*n),
                Value::BigInt(n) => *n as f64,
                Value::Numeric { scaled, scale, .. } => {
                    (*scaled as f64) / f64_powi(10.0, i32::from(*scale))
                }
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "setseed() needs numeric, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if !(-1.0..=1.0).contains(&seed) {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "setseed parameter {seed} is out of allowed range [-1,1]"
                    ),
                });
            }
            super::math::prng_seed(seed);
            // v7.39 (read01 round 79) — setseed returns VOID, which is not NULL:
            // PG prints it as the empty string, so `'x:' || setseed(0.5)::text`
            // is `x:`, not NULL. SPG returned NULL and swallowed the whole
            // surrounding expression.
            //
            // v8.0 — an empty TEXT was the closest thing available then.
            // `Value::Void` exists now, so the value is the type it
            // claims to be: `pg_typeof(setseed(0.5))` said `text` and
            // now says `void`, and the rendering is unchanged.
            Ok(Value::Void)
        }
        // v7.17.0 — PG `gen_random_uuid()` (built-in, no extension)
        // and the historical uuid-ossp `uuid_generate_v4()` alias.
        // Both produce a RFC 4122 v4 (random) UUID. This is the
        // function Django / Rails / Hibernate emit in `id UUID
        // PRIMARY KEY DEFAULT gen_random_uuid()`, the modern
        // default PK pattern.
        // v7.37.17 (17.6 siblings) — PG 16+ random_normal(mean,
        // stddev) uses Box-Muller to produce a normally-
        // distributed random number. Real implementation using
        // the internal prng.
        "random_normal" => {
            if args.len() > 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("random_normal"), types: arg_type_list(args) });
            }
            let mean = if args.is_empty() {
                0.0
            } else {
                match &args[0] {
                    Value::Null => return Ok(Value::Null),
                    Value::Float(f) => *f,
                    Value::Int(n) => f64::from(*n),
                    Value::SmallInt(n) => f64::from(*n),
                    Value::BigInt(n) => *n as f64,
                    Value::Numeric { scaled, scale, .. } => {
                        (*scaled as f64) / f64_powi(10.0, i32::from(*scale))
                    }
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "random_normal(): mean must be numeric, got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                }
            };
            let stddev = if args.len() < 2 {
                1.0
            } else {
                match &args[1] {
                    Value::Null => return Ok(Value::Null),
                    Value::Float(f) => *f,
                    Value::Int(n) => f64::from(*n),
                    Value::SmallInt(n) => f64::from(*n),
                    Value::BigInt(n) => *n as f64,
                    Value::Numeric { scaled, scale, .. } => {
                        (*scaled as f64) / f64_powi(10.0, i32::from(*scale))
                    }
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "random_normal(): stddev must be numeric, got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                }
            };
            // Marsaglia polar method (avoids no_std cos/sin):
            // Pick u, v uniform in [-1, 1] until s = u²+v² ∈ (0, 1);
            // then z = u * sqrt(-2 ln s / s).
            let mut z = 0.0f64;
            for _ in 0..16 {
                let u = 2.0 * super::math::prng_next_f64() - 1.0;
                let v = 2.0 * super::math::prng_next_f64() - 1.0;
                let s = u * u + v * v;
                if s > 0.0 && s < 1.0 {
                    let factor = super::math::f64_sqrt(
                        -2.0 * super::math::f64_ln(s) / s,
                    );
                    z = u * factor;
                    break;
                }
            }
            Ok(Value::Float(mean + stddev * z))
        }
        "gen_random_uuid" | "uuid_generate_v4" => {
            if !args.is_empty() {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            Ok(Value::Uuid(gen_random_uuid_bytes()))
        }
        // v7.39 (round 416) — MySQL's `UUID()` returns the 36-char text form
        // (`8-4-4-4-12` hex with hyphens), typed CHAR(36) — so callers'
        // `LENGTH(UUID()) = 36` and `UUID() REGEXP '...'` work directly. PG's
        // `gen_random_uuid()` returns the typed UUID and stays that way; this
        // is the MySQL-only spelling.
        //
        // Version is UUID **v7** (RFC 9562): 48-bit big-endian unix-millis
        // timestamp in bytes 0..6, then random with the version=7 nibble and
        // variant=10 bits pinned. Rationale: MariaDB emits v1 (time + MAC),
        // which likewise sorts by insertion time — so downstream B-tree index
        // fragmentation stays low. v7 keeps the sortable property WITHOUT
        // leaking the MAC (v1's known privacy issue), and is the current RFC
        // spelling; v4's fully-random layout would satisfy the format check
        // but lose the sort locality MariaDB users rely on. If the session
        // has no wall clock (embedded, `ctx.engine.clock == None`), the ts
        // bytes are zeroed and the UUID is effectively v4-random.
        "uuid" if ctx.mysql_dialect => {
            if !args.is_empty() {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("uuid"), types: arg_type_list(args) });
            }
            let mut b = gen_random_uuid_bytes();
            // Overlay 48-bit unix_ts_ms in big-endian across bytes 0..6.
            let ts_ms = ctx
                .clock
                .map(|c| c().div_euclid(1000))
                .unwrap_or(0)
                .max(0) as u64;
            b[0] = ((ts_ms >> 40) & 0xff) as u8;
            b[1] = ((ts_ms >> 32) & 0xff) as u8;
            b[2] = ((ts_ms >> 24) & 0xff) as u8;
            b[3] = ((ts_ms >> 16) & 0xff) as u8;
            b[4] = ((ts_ms >> 8) & 0xff) as u8;
            b[5] = (ts_ms & 0xff) as u8;
            // Version 7: top nibble of byte 6 = 0111.
            b[6] = (b[6] & 0x0f) | 0x70;
            // Variant 1 (RFC 4122/9562): top two bits of byte 8 = 10.
            b[8] = (b[8] & 0x3f) | 0x80;
            let text = alloc::format!(
                "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
                b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
                b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15],
            );
            Ok(Value::text(text))
        }
        // v7.37.17 (17.6 siblings) — uuid-ossp namespace constants
        // + uuid_generate_v5 (SHA-1 name-based) + v3 (MD5).
        "uuid_nil" => {
            if !args.is_empty() {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("uuid_nil"), types: arg_type_list(args) });
            }
            Ok(Value::Uuid([0u8; 16]))
        }
        "uuid_ns_dns" => Ok(Value::Uuid([
            0x6b, 0xa7, 0xb8, 0x10, 0x9d, 0xad, 0x11, 0xd1,
            0x80, 0xb4, 0x00, 0xc0, 0x4f, 0xd4, 0x30, 0xc8,
        ])),
        "uuid_ns_url" => Ok(Value::Uuid([
            0x6b, 0xa7, 0xb8, 0x11, 0x9d, 0xad, 0x11, 0xd1,
            0x80, 0xb4, 0x00, 0xc0, 0x4f, 0xd4, 0x30, 0xc8,
        ])),
        "uuid_ns_oid" => Ok(Value::Uuid([
            0x6b, 0xa7, 0xb8, 0x12, 0x9d, 0xad, 0x11, 0xd1,
            0x80, 0xb4, 0x00, 0xc0, 0x4f, 0xd4, 0x30, 0xc8,
        ])),
        "uuid_ns_x500" => Ok(Value::Uuid([
            0x6b, 0xa7, 0xb8, 0x14, 0x9d, 0xad, 0x11, 0xd1,
            0x80, 0xb4, 0x00, 0xc0, 0x4f, 0xd4, 0x30, 0xc8,
        ])),
        // uuid_generate_v5(namespace, name) — SHA-1 name-based UUID.
        // Deterministic: same (ns, name) always yields the same UUID.
        "uuid_generate_v5" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("uuid_generate_v5"), types: arg_type_list(args) });
            }
            let ns = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Uuid(b) => *b,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "uuid_generate_v5(): namespace must be uuid, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let name = match &args[1] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "uuid_generate_v5(): name must be text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            use sha1::{Digest, Sha1};
            let mut h = Sha1::new();
            h.update(ns);
            h.update(name.as_bytes());
            let digest = h.finalize();
            let mut b = [0u8; 16];
            b.copy_from_slice(&digest[..16]);
            b[6] = (b[6] & 0x0F) | 0x50; // version 5
            b[8] = (b[8] & 0x3F) | 0x80; // variant 10xx
            Ok(Value::Uuid(b))
        }
        // uuid_generate_v3(namespace, name) — MD5 name-based UUID.
        "uuid_generate_v3" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("uuid_generate_v3"), types: arg_type_list(args) });
            }
            let ns = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Uuid(b) => *b,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "uuid_generate_v3(): namespace must be uuid, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let name = match &args[1] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "uuid_generate_v3(): name must be text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            use md5::{Digest, Md5};
            let mut h = Md5::new();
            h.update(ns);
            h.update(name.as_bytes());
            let digest = h.finalize();
            let mut b = [0u8; 16];
            b.copy_from_slice(&digest);
            b[6] = (b[6] & 0x0F) | 0x30; // version 3
            b[8] = (b[8] & 0x3F) | 0x80; // variant 10xx
            Ok(Value::Uuid(b))
        }
        // v7.37.17 (17.6 siblings) — PG 18 uuidv7() — time-ordered
        // UUID v7 (RFC 9562). 48-bit millis-since-epoch prefix + a
        // 12-bit intra-millisecond monotonic counter + random tail;
        // sorts by generation time, making it the preferred PK for
        // write-heavy indexes.
        //
        // v7.38 (read01 P6.08) — the prefix is now the host wall clock
        // (µs → ms) when one is attached, giving a real time-ordered
        // value; with no host clock it falls back to the deterministic
        // 2020-01-01 anchor. Either way the process-wide monotonic guard
        // (`uuidv7_monotonic`) keeps successive UUIDs strictly ordered
        // within a millisecond and across a backward clock step.
        "uuidv7" | "uuid_generate_v7" | "gen_uuid_v7" => {
            // v7.39 (round 510) — `uuidv7(shift interval)` offsets the
            // embedded timestamp, which is how PG18 lets a caller mint an
            // id ordered as of another moment. A NULL shift is NULL.
            let shift_us: i64 = match args.len() {
                0 => 0,
                1 => match &args[0] {
                    Value::Null => return Ok(Value::Null),
                    Value::Interval { months, days, micros, kind } => {
                        // Months are calendar-relative; PG's own shift is
                        // applied to a millisecond clock, so approximate the
                        // month and day parts the same way its interval →
                        // µs conversion does.
                        // v7.38.19 — an infinite interval has no finite
                        // shift; the caller refuses it before reaching
                        // here, and `kind` is named to say the field was
                        // considered rather than skipped.
                        let _ = kind;
                        micros
                            .saturating_add(i64::from(*days) * 86_400_000_000)
                            .saturating_add(i64::from(*months) * 30 * 86_400_000_000)
                    }
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "{name}() shift must be an interval, got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                },
                n => {
                    return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
                }
            };
            const ANCHOR_MS: u64 = 1_577_836_800_000;
            let rand_b = super::math::prng_next_u64();
            let base_ms = match ctx.clock {
                Some(f) => ((f().saturating_add(shift_us)).max(0) as u64) / 1000,
                None => (ANCHOR_MS as i64).saturating_add(shift_us / 1000).max(0) as u64,
            };
            let (ts, counter) = super::math::uuidv7_monotonic(base_ms);
            let mut b = [0u8; 16];
            // 48-bit big-endian timestamp.
            b[0] = (ts >> 40) as u8;
            b[1] = (ts >> 32) as u8;
            b[2] = (ts >> 24) as u8;
            b[3] = (ts >> 16) as u8;
            b[4] = (ts >> 8) as u8;
            b[5] = ts as u8;
            // ver (7) in high nibble of byte 6 + the 12-bit monotonic
            // counter in the `rand_a` field (RFC 9562 method 2).
            b[6] = 0x70 | ((counter >> 8) & 0x0F) as u8;
            b[7] = counter as u8;
            // variant (10xx) in byte 8 + rand_b tail.
            b[8] = 0x80 | ((rand_b >> 56) & 0x3F) as u8;
            b[9] = (rand_b >> 48) as u8;
            b[10] = (rand_b >> 40) as u8;
            b[11] = (rand_b >> 32) as u8;
            b[12] = (rand_b >> 24) as u8;
            b[13] = (rand_b >> 16) as u8;
            b[14] = (rand_b >> 8) as u8;
            b[15] = rand_b as u8;
            Ok(Value::Uuid(b))
        }
        // PG 18 uuid_extract_version(uuid) — the version nibble.
        "uuid_extract_version" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("uuid_extract_version"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Uuid(b) => Ok(Value::Int(i32::from(b[6] >> 4))),
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "uuid_extract_version() needs uuid, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // PG 18 uuid_extract_timestamp(uuid) — the 48-bit millis
        // prefix of a v7 UUID as a timestamp. NULL for non-v7.
        "uuid_extract_timestamp" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("uuid_extract_timestamp"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Uuid(b) => {
                    let version = b[6] >> 4;
                    if version != 7 {
                        return Ok(Value::Null);
                    }
                    let ms: u64 = (u64::from(b[0]) << 40)
                        | (u64::from(b[1]) << 32)
                        | (u64::from(b[2]) << 24)
                        | (u64::from(b[3]) << 16)
                        | (u64::from(b[4]) << 8)
                        | u64::from(b[5]);
                    Ok(Value::Timestamp((ms as i64).saturating_mul(1000)))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "uuid_extract_timestamp() needs uuid, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        "sign" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("sign"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.38 (read01) — PG's sign over an integer resolves to the
                // float8 overload (`pg_typeof(sign(-5))` = double precision).
                Value::SmallInt(n) => Ok(Value::Float(f64::from(n.signum()))),
                Value::Int(n) => Ok(Value::Float(f64::from(n.signum()))),
                #[allow(clippy::cast_precision_loss)]
                Value::BigInt(n) => Ok(Value::Float(n.signum() as f64)),
                Value::Float(x) => {
                    let s = if *x > 0.0 {
                        1.0
                    } else if *x < 0.0 {
                        -1.0
                    } else {
                        0.0
                    };
                    Ok(Value::Float(s))
                }
                // PG `sign(numeric)` is scale 0 (`sign(-5.5)` renders `-1`, not
                // `-1.0`), not the argument's own scale.
                Value::Numeric { scaled, .. } => Ok(Value::Numeric {
                    scaled: scaled.signum(),
                    scale: 0,
                    kind: spg_storage::NumericKind::Finite,
                }),
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!("sign() needs numeric, got {}", crate::conversions::pg_type_name_for_error_opt(other.data_type())),
                }),
            }
        }
        "sqrt" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("sqrt"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.38 (read01, C4) — sqrt(numeric) stays NUMERIC (PG types it
                // numeric, not double), exact to PG's ~16-significant-digit
                // display scale. Integer sqrt on the arbitrary-precision value.
                v @ (Value::Numeric { kind: spg_storage::NumericKind::Finite, .. }
                | Value::NumericBig(_)) => {
                    let big = crate::eval::binop::value_to_bignum(v).ok_or_else(|| {
                        EvalError::TypeMismatch {
                            detail: "sqrt(): numeric conversion".into(),
                        }
                    })?;
                    if big.parts().0 {
                        return Err(EvalError::TypeMismatch {
                            detail: "cannot take square root of a negative number".into(),
                        });
                    }
                    let rscale = crate::numeric::sqrt_display_scale_big(&big);
                    let root = big.sqrt(rscale).ok_or_else(|| EvalError::TypeMismatch {
                        detail: "cannot take square root of a negative number".into(),
                    })?;
                    Ok(crate::eval::binop::bignum_to_value(root))
                }
                v => {
                    let x = value_to_f64(v).ok_or_else(|| EvalError::TypeMismatch {
                        detail: alloc::format!("sqrt() needs numeric, got {}", crate::conversions::pg_type_name_for_error_opt(v.data_type())),
                    })?;
                    if x < 0.0 {
                        return Err(EvalError::TypeMismatch {
                            detail: "cannot take square root of a negative number".into(),
                        });
                    }
                    if x == 0.0 {
                        return Ok(Value::Float(0.0));
                    }
                    Ok(Value::Float(f64_sqrt(x)))
                }
            }
        }
        "power" | "pow" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            // v7.39 (read01 numeric.c) — NUMERIC power follows the POSIX
            // pow(3) special-value table: NaN^0 = 1 and 1^NaN = 1 (all other
            // NaN inputs yield NaN), and infinities resolve by the sign /
            // magnitude rules below. Error conditions still apply first.
            {
                use spg_storage::NumericKind as K;
                // An unknown-type literal ('NaN', 'inf') resolves to numeric
                // in PG when the other operand is numeric.
                let spec = |v: &Value<'_>| match v {
                    Value::Numeric { kind, .. } if *kind != K::Finite => Some(*kind),
                    Value::Text(s) => crate::numeric::parse_numeric_special(s),
                    // A special that arrived as a float ('NaN' literal
                    // pre-coerced by the arg table) follows the same table —
                    // POSIX pow(3) rules govern the double overload too.
                    Value::Float(f) if f.is_nan() => Some(K::NaN),
                    Value::Float(f) if *f == f64::INFINITY => Some(K::PosInf),
                    Value::Float(f) if *f == f64::NEG_INFINITY => Some(K::NegInf),
                    _ => None,
                };
                let (s1, s2) = (spec(&args[0]), spec(&args[1]));
                if s1.is_some() || s2.is_some() {
                    let fin = |v: &Value<'_>| match v {
                        Value::Text(s) => {
                            spg_storage::bignum::BigNumeric::from_decimal_str(s)
                        }
                        Value::Float(f) if f.is_finite() => {
                            spg_storage::bignum::BigNumeric::from_decimal_str(
                                &alloc::format!("{f}"),
                            )
                        }
                        _ => crate::eval::binop::value_to_bignum(v),
                    };
                    let one = || Value::Numeric {
                        scaled: 1,
                        scale: 0,
                        kind: K::Finite,
                    };
                    if s1 == Some(K::NaN) {
                        if let Some(b) = fin(&args[1]) {
                            if b.is_zero() {
                                return Ok(one());
                            }
                        }
                        return Ok(Value::numeric_special(K::NaN));
                    }
                    if s2 == Some(K::NaN) {
                        if let Some(a) = fin(&args[0]) {
                            if a.cmp(&spg_storage::bignum::BigNumeric::from_i128(1, 0))
                                == core::cmp::Ordering::Equal
                            {
                                return Ok(one());
                            }
                        }
                        return Ok(Value::numeric_special(K::NaN));
                    }
                    // Signs: -1 / 0 / +1 for finite values, ±1 for infinities.
                    let sign = |v: &Value<'_>, s: Option<K>| -> i8 {
                        match s {
                            Some(K::PosInf) => 1,
                            Some(K::NegInf) => -1,
                            _ => match fin(v) {
                                Some(b) if b.is_zero() => 0,
                                Some(b) if b.parts().0 => -1,
                                _ => 1,
                            },
                        }
                    };
                    let (sign1, sign2) = (sign(&args[0], s1), sign(&args[1], s2));
                    if sign1 == 0 && sign2 < 0 {
                        return Err(EvalError::TypeMismatch {
                            detail: "zero raised to a negative power is undefined".into(),
                        });
                    }
                    // Infinite exponents count as integral here (PG).
                    let y_integral = s2.is_some()
                        || fin(&args[1]).is_some_and(|b| {
                            b.round_to(0).cmp(&b) == core::cmp::Ordering::Equal
                        });
                    if sign1 < 0 && !y_integral {
                        return Err(EvalError::TypeMismatch {
                            detail: "a negative number raised to a non-integer power \
                                     yields a complex result"
                                .into(),
                        });
                    }
                    let zero = || Value::Numeric {
                        scaled: 0,
                        scale: 0,
                        kind: K::Finite,
                    };
                    let x_fin = fin(&args[0]);
                    if let Some(a) = &x_fin {
                        if a.cmp(&spg_storage::bignum::BigNumeric::from_i128(1, 0))
                            == core::cmp::Ordering::Equal
                        {
                            return Ok(one());
                        }
                    }
                    if sign2 == 0 {
                        return Ok(one());
                    }
                    if sign1 == 0 && sign2 > 0 {
                        return Ok(zero());
                    }
                    if s2.is_some() {
                        // y = ±Inf: x = -1 → 1; |x| > 1 matches sign(y) → Inf,
                        // otherwise 0.
                        let abs_x_gt_one = match &x_fin {
                            None => true,
                            Some(a) => {
                                if a.cmp(&spg_storage::bignum::BigNumeric::from_i128(-1, 0))
                                    == core::cmp::Ordering::Equal
                                {
                                    return Ok(one());
                                }
                                let (_, limbs, scale) = a.parts();
                                let abs = spg_storage::bignum::BigNumeric::from_parts(
                                    false,
                                    limbs.to_vec(),
                                    scale,
                                );
                                abs.cmp(&spg_storage::bignum::BigNumeric::from_i128(1, 0))
                                    == core::cmp::Ordering::Greater
                            }
                        };
                        return Ok(if abs_x_gt_one == (sign2 > 0) {
                            Value::numeric_special(K::PosInf)
                        } else {
                            zero()
                        });
                    }
                    if s1 == Some(K::PosInf) {
                        return Ok(if sign2 > 0 {
                            Value::numeric_special(K::PosInf)
                        } else {
                            zero()
                        });
                    }
                    // x = -Inf, y finite: negative y → 0; positive odd
                    // integer y → -Inf, other positive y → +Inf.
                    if sign2 < 0 {
                        return Ok(zero());
                    }
                    let y_odd = fin(&args[1]).is_some_and(|b| {
                        let t = b.round_to(0).to_decimal_str();
                        t.bytes().last().is_some_and(|c| (c - b'0') % 2 == 1)
                    });
                    return Ok(Value::numeric_special(if y_odd {
                        K::NegInf
                    } else {
                        K::PosInf
                    }));
                }
            }
            // v7.38 (read01) — PG's `^` / power() are numeric whenever either
            // operand is numeric and neither is float (`2 ^ 0.5` → numeric),
            // and double when both are integers (`2 ^ 10` → double). Promote an
            // integer operand to numeric here so the exact / pow_numeric paths
            // below fire for an integer base as well as a numeric one.
            let promoted: Option<[Value<'static>; 2]> = {
                let is_float = |v: &Value| matches!(v, Value::Float(_) | Value::Real(_));
                let is_num = |v: &Value| {
                    matches!(v, Value::Numeric { .. } | Value::NumericBig(_))
                };
                if !is_float(&args[0])
                    && !is_float(&args[1])
                    && (is_num(&args[0]) || is_num(&args[1]))
                {
                    let as_num = |v: &Value| -> Value<'static> {
                        match v {
                            Value::SmallInt(n) => Value::Numeric {
                                scaled: i128::from(*n),
                                scale: 0,
                                kind: spg_storage::NumericKind::Finite,
                            },
                            Value::Int(n) => Value::Numeric {
                                scaled: i128::from(*n),
                                scale: 0,
                                kind: spg_storage::NumericKind::Finite,
                            },
                            Value::BigInt(n) => Value::Numeric {
                                scaled: i128::from(*n),
                                scale: 0,
                                kind: spg_storage::NumericKind::Finite,
                            },
                            other => other.clone().into_owned(),
                        }
                    };
                    Some([as_num(&args[0]), as_num(&args[1])])
                } else {
                    None
                }
            };
            let args: &[Value] = promoted.as_ref().map_or(args, <[Value; 2]>::as_slice);
            // v7.38 (read01, T5) — a NUMERIC base raised to a non-negative
            // integer exponent is exact and returns NUMERIC (PG types
            // `numeric ^` / power(numeric, …) as numeric). The display scale
            // follows PG: rscale = 17 − (integer digits) for |result| ≥ 1, else
            // 16. Fractional / negative exponents need numeric ln/exp and stay
            // on the float path below. (An integer base like `2 ^ 10` is double
            // in PG, so this only fires for a Numeric base.)
            if let Value::Numeric {
                scaled: base_scaled,
                scale: base_scale,
             .. } = &args[0]
            {
                let exp_int: Option<u32> = match &args[1] {
                    Value::SmallInt(n) if *n >= 0 => Some(u32::from(*n as u16)),
                    Value::Int(n) if *n >= 0 => Some(*n as u32),
                    Value::BigInt(n) if u32::try_from(*n).is_ok() => Some(*n as u32),
                    Value::Numeric { scaled, scale: 0 , .. }
                        if *scaled >= 0 && *scaled <= i128::from(u32::MAX) =>
                    {
                        Some(*scaled as u32)
                    }
                    _ => None,
                };
                if let Some(n) = exp_int {
                    let result_scale = u32::from(*base_scale) * n;
                    // Keep the exact scale in a range where 10^scale fits i128.
                    if result_scale <= 38 {
                        let mut acc: i128 = 1;
                        let mut ok = true;
                        for _ in 0..n {
                            match acc.checked_mul(*base_scaled) {
                                Some(v) => acc = v,
                                None => {
                                    ok = false;
                                    break;
                                }
                            }
                        }
                        let exact_scale = result_scale as u16;
                        let int_part = if exact_scale == 0 {
                            acc.abs()
                        } else {
                            acc.abs() / 10i128.pow(result_scale)
                        };
                        let display_rscale: u16 = if int_part == 0 {
                            16
                        } else {
                            let mut d = 0u32;
                            let mut t = int_part;
                            while t > 0 {
                                d += 1;
                                t /= 10;
                            }
                            17u32.saturating_sub(d).min(16) as u16
                        };
                        let final_scaled = if !ok {
                            None
                        } else if display_rscale >= exact_scale {
                            10i128
                                .checked_pow(u32::from(display_rscale - exact_scale))
                                .and_then(|bump| acc.checked_mul(bump))
                        } else {
                            let drop = 10i128.pow(u32::from(exact_scale - display_rscale));
                            let half = drop / 2;
                            Some(if acc >= 0 {
                                (acc + half) / drop
                            } else {
                                (acc - half) / drop
                            })
                        };
                        if let Some(scaled) = final_scaled {
                            return Ok(Value::Numeric {
                                scaled,
                                scale: display_rscale,
                             kind: spg_storage::NumericKind::Finite });
                        }
                        // Overflow (result exceeds i128 / >38 digits) — fall to
                        // the float path until bignum lands (S1.1b).
                    }
                }
            }
            let x = value_to_f64(&args[0]).ok_or_else(|| EvalError::TypeMismatch {
                detail: "power() needs numeric x".into(),
            })?;
            let y = value_to_f64(&args[1]).ok_or_else(|| EvalError::TypeMismatch {
                detail: "power() needs numeric y".into(),
            })?;
            // v7.38 (S1.1b) — a NUMERIC base with a fractional or negative
            // exponent is exact NUMERIC in PG: x^y = exp(y · ln(x)). (The
            // non-negative integer exponent is handled exactly above; an
            // integer base like `2 ^ 0.5` is double in PG, so this only fires
            // for a Numeric base.) x must be positive; x=0 with y<=0 is
            // undefined; a negative base with a fractional exponent is complex.
            if matches!(
                args[0],
                Value::Numeric { kind: spg_storage::NumericKind::Finite, .. } | Value::NumericBig(_)
            ) {
                let base = crate::eval::binop::value_to_bignum(&args[0]);
                let exp_b = crate::eval::binop::value_to_bignum(&args[1]);
                if let (Some(base), Some(exp_b)) = (base, exp_b) {
                    if base.is_zero() {
                        if !exp_b.parts().0 && !exp_b.is_zero() {
                            // PG renders 0^y at the standard 16-digit rscale.
                            return Ok(crate::eval::binop::bignum_to_value(
                                spg_storage::bignum::BigNumeric::from_i128(0, 16),
                            ));
                        }
                        return Err(EvalError::TypeMismatch {
                            detail: "zero raised to a negative power is undefined".into(),
                        });
                    }
                    if base.parts().0 {
                        return Err(EvalError::TypeMismatch {
                            detail: "a negative number raised to a non-integer power yields a complex result".into(),
                        });
                    }
                    if let Some(ln_base) = base.pow_numeric(&exp_b) {
                        return Ok(crate::eval::binop::bignum_to_value(ln_base));
                    }
                }
            }
            // v7.39 (round 254) — PG refuses a zero base with a negative
            // exponent for EVERY type in the tower (probed: int, bigint,
            // smallint, float8 and the `^` operator all raise). This check
            // used to sit below the integer-exponent fast path, so only the
            // NUMERIC overload above reached it and `power(0, -1)` answered
            // Infinity instead of erroring.
            if x == 0.0 && y < 0.0 {
                return Err(EvalError::TypeMismatch {
                    detail: "zero raised to a negative power is undefined".into(),
                });
            }
            // Integer-exponent fast path.
            let y_int = y as i32;
            if (y_int as f64) == y && y.abs() < 1024.0 {
                let result = f64_powi(x, y_int);
                return Ok(Value::Float(result));
            }
            // Fractional exponent — only defined for x >= 0 in real
            // arithmetic. Negative x raised to fractional power is
            // complex; reject cleanly.
            if x < 0.0 {
                return Err(EvalError::TypeMismatch {
                    detail: "a negative number raised to a non-integer power yields a complex result"
                        .into(),
                });
            }
            if x == 0.0 {
                return Ok(Value::Float(0.0));
            }
            // v7.39 (read01 round 79) — one correctly-rounded pow(), not
            // exp(y * ln(x)), which compounds two transcendentals' error.
            Ok(Value::Float(super::math::f64_pow(x, y)))
        }
        // v7.37.17 (17.6 siblings) — div(y, x) — integer quotient
        // (truncated division). PG's div works on numeric; SPG
        // dispatches int/bigint/float.
        "div" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("div"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            // v7.39 (round 254) — PG declares only `div(numeric, numeric)`,
            // so every overload answers NUMERIC (the rendered digits are
            // identical; `pg_typeof(div(9,4))` was the visible divergence).
            // The zero-divisor message is PG's bare "division by zero" —
            // the `div(): ` prefix was an internal leak.
            let num = |n: i128| {
                Ok(Value::Numeric {
                    scaled: n,
                    scale: 0,
                    kind: spg_storage::NumericKind::Finite,
                })
            };
            let div_zero = || EvalError::TypeMismatch {
                detail: alloc::string::String::from("division by zero"),
            };
            match (&args[0], &args[1]) {
                (Value::Int(a), Value::Int(b)) => {
                    if *b == 0 {
                        return Err(div_zero());
                    }
                    num(i128::from(a.wrapping_div(*b)))
                }
                (Value::BigInt(a), Value::BigInt(b)) => {
                    if *b == 0 {
                        return Err(div_zero());
                    }
                    num(i128::from(a.wrapping_div(*b)))
                }
                (a, b) => {
                    // Widen mixed numeric to f64, truncate.
                    let x = value_to_f64(a).ok_or_else(|| EvalError::TypeMismatch {
                        detail: "div() needs numeric args".into(),
                    })?;
                    let y = value_to_f64(b).ok_or_else(|| EvalError::TypeMismatch {
                        detail: "div() needs numeric args".into(),
                    })?;
                    if y == 0.0 {
                        return Err(div_zero());
                    }
                    #[allow(clippy::cast_possible_truncation)]
                    num((x / y) as i128)
                }
            }
        }
        // v7.37.17 (17.6 siblings) — PG 17+ erf(x) / erfc(x) — the
        // Gauss error function + complement, via libm.
        "erf" | "erfc" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let x = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Float(f) => *f,
                Value::Int(n) => f64::from(*n),
                Value::SmallInt(n) => f64::from(*n),
                Value::BigInt(n) => *n as f64,
                Value::Numeric { scaled, scale, .. } => {
                    (*scaled as f64) / f64_powi(10.0, i32::from(*scale))
                }
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "{name}() needs numeric, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let r = if name == "erf" { libm::erf(x) } else { libm::erfc(x) };
            Ok(Value::Float(r))
        }
        "mod" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("mod"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            // v7.39 (round 372) — MySQL's MOD(x, 0) is NULL, not the PG
            // "division by zero" error (matches `x % 0`).
            if ctx.mysql_dialect && crate::eval::value_is_zero(&args[1]) {
                return Ok(Value::Null);
            }
            // NUMERIC operands: PG returns an exact numeric remainder
            // (`mod(7.5, 2.0) = 1.5`). Align the two scales, then take the
            // truncated i128 remainder (sign of the dividend, like `%`).
            if matches!(args[0], Value::Numeric { .. }) || matches!(args[1], Value::Numeric { .. })
            {
                let as_num = |v: &Value| -> Option<(i128, u16)> {
                    match v {
                        Value::SmallInt(n) => Some((i128::from(*n), 0)),
                        Value::Int(n) => Some((i128::from(*n), 0)),
                        Value::BigInt(n) => Some((i128::from(*n), 0)),
                        Value::Numeric { scaled, scale, .. } => Some((*scaled, *scale)),
                        _ => None,
                    }
                };
                if let (Some((ys, ysc)), Some((xs, xsc))) = (as_num(&args[0]), as_num(&args[1])) {
                    let common = ysc.max(xsc);
                    let ya = ys.checked_mul(10i128.pow(u32::from(common - ysc)));
                    let xa = xs.checked_mul(10i128.pow(u32::from(common - xsc)));
                    if let (Some(ya), Some(xa)) = (ya, xa) {
                        if xa == 0 {
                            return Err(EvalError::TypeMismatch {
                                detail: "division by zero".into(),
                            });
                        }
                        return Ok(Value::Numeric {
                            scaled: ya.wrapping_rem(xa),
                            scale: common,
                         kind: spg_storage::NumericKind::Finite });
                    }
                }
            }
            // FLOAT operands: C-style `fmod` (sign of the dividend).
            if matches!(args[0], Value::Float(_)) || matches!(args[1], Value::Float(_)) {
                #[allow(clippy::cast_precision_loss)]
                let as_f = |v: &Value| -> Option<f64> {
                    match v {
                        Value::SmallInt(n) => Some(f64::from(*n)),
                        Value::Int(n) => Some(f64::from(*n)),
                        Value::BigInt(n) => Some(*n as f64),
                        Value::Float(x) => Some(*x),
                        Value::Numeric { scaled, scale, .. } => {
                            Some((*scaled as f64) / (10i128.pow(u32::from(*scale)) as f64))
                        }
                        _ => None,
                    }
                };
                if let (Some(a), Some(b)) = (as_f(&args[0]), as_f(&args[1])) {
                    if b == 0.0 {
                        return Err(EvalError::TypeMismatch {
                            detail: "division by zero".into(),
                        });
                    }
                    return Ok(Value::Float(a % b));
                }
            }
            let to_i64 = |v: &Value| -> Result<i64, EvalError> {
                match v {
                    Value::SmallInt(x) => Ok(i64::from(*x)),
                    Value::Int(x) => Ok(i64::from(*x)),
                    Value::BigInt(x) => Ok(*x),
                    other => Err(EvalError::TypeMismatch {
                        detail: alloc::format!("mod() needs integer, got {}", crate::conversions::pg_type_name_for_error_opt(other.data_type())),
                    }),
                }
            };
            let y = to_i64(&args[0])?;
            let x = to_i64(&args[1])?;
            if x == 0 {
                return Err(EvalError::TypeMismatch {
                    detail: "division by zero".into(),
                });
            }
            // Rust's `%` operator on signed integers follows the
            // dividend's sign — same as PG.
            let result = y % x;
            // Pick the narrowest type that holds the result.
            if let Ok(small) = i16::try_from(result) {
                if matches!(args[0], Value::SmallInt(_)) && matches!(args[1], Value::SmallInt(_)) {
                    return Ok(Value::SmallInt(small));
                }
            }
            if let Ok(int_) = i32::try_from(result) {
                if !matches!(args[0], Value::BigInt(_)) && !matches!(args[1], Value::BigInt(_)) {
                    return Ok(Value::Int(int_));
                }
            }
            Ok(Value::BigInt(result))
        }
        // textcat / byteacat — the catalog names behind the ||
        // concatenation operator (strict: NULL in → NULL out,
        // unlike the variadic concat() which skips NULLs).
        "textcat" | "byteacat" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            match (&args[0], &args[1]) {
                (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
                (Value::Text(a), Value::Text(b)) => {
                    Ok(Value::text(alloc::format!("{a}{b}")))
                }
                (Value::Bytes(a), Value::Bytes(b)) => {
                    let mut out =
                        alloc::vec::Vec::with_capacity(a.len() + b.len());
                    out.extend_from_slice(a);
                    out.extend_from_slice(b);
                    Ok(Value::Bytes(alloc::borrow::Cow::Owned(out)))
                }
                _ => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "{name}() needs matching text/bytea args"
                    ),
                }),
            }
        }
        // The *_larger / *_smaller catalog names are the pairwise
        // internals PG's MAX/MIN aggregates reference in pg_proc —
        // introspecting drivers occasionally call them by name.
        // Same comparison machinery as greatest/least.
        // v7.39 (round 516) — the catalog names for functions SPG already
        // has under their user-facing spelling. PG exposes both, and a
        // catalog query or a generated view can call either.
        "numeric_ln" if args.len() == 1 => apply_function_dispatch("ln", args, ctx),
        "numeric_sqrt" if args.len() == 1 => apply_function_dispatch("sqrt", args, ctx),
        "numeric_exp" if args.len() == 1 => apply_function_dispatch("exp", args, ctx),
        "numeric_log" if args.len() == 2 => apply_function_dispatch("log", args, ctx),
        "numeric_div_trunc" if args.len() == 2 => apply_function_dispatch("div", args, ctx),
        "textlen" if args.len() == 1 => apply_function_dispatch("length", args, ctx),
        // The aggregate transition functions for `count`: +1 and -1 on a
        // bigint. NULL in, NULL out.
        "int8inc" | "int8dec" if args.len() == 1 => match &args[0] {
            Value::Null => Ok(Value::Null),
            Value::BigInt(n) => Ok(Value::BigInt(if name == "int8inc" {
                n.saturating_add(1)
            } else {
                n.saturating_sub(1)
            })),
            Value::Int(n) => Ok(Value::BigInt(i64::from(*n) + if name == "int8inc" { 1 } else { -1 })),
            other => Err(EvalError::TypeMismatch {
                detail: alloc::format!("{name}() takes a bigint, got {}", crate::conversions::pg_type_name_for_error_opt(other.data_type())),
            }),
        },
        // `nameconcatoid('abc', 42)` is `abc_42` — PG builds a unique name
        // by appending the oid, truncating the stem so the result fits a
        // NAME (63 bytes).
        "nameconcatoid" if args.len() == 2 => match (&args[0], &args[1]) {
            (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
            (a, b) => {
                let suffix = alloc::format!("_{}", crate::eval::value_to_text(b));
                let stem = crate::eval::value_to_text(a);
                let room = 63usize.saturating_sub(suffix.len());
                let cut = stem
                    .char_indices()
                    .map(|(i, _)| i)
                    .chain(core::iter::once(stem.len()))
                    .take_while(|i| *i <= room)
                    .last()
                    .unwrap_or(0);
                Ok(Value::text(alloc::format!("{}{suffix}", &stem[..cut])))
            }
        },
        "greatest" | "least" | "text_larger" | "text_smaller"
        | "bytea_larger" | "bytea_smaller" | "int2larger" | "int2smaller"
        | "int4larger" | "int4smaller" | "int8larger" | "int8smaller"
        | "float4larger" | "float4smaller" | "float8larger"
        | "float8smaller" | "numeric_larger" | "numeric_smaller"
        | "date_larger" | "date_smaller" | "timestamp_larger"
        | "timestamp_smaller" | "interval_larger" | "interval_smaller"
        // v7.39 (round 516) — the rest of PG's per-type larger/smaller
        // catalog functions. They are this arm already: the comparison is
        // the type's own, and `is_greatest` reads the name's suffix.
        | "oidlarger" | "oidsmaller" | "network_larger" | "network_smaller"
        | "bpchar_larger" | "bpchar_smaller" | "tidlarger" | "tidsmaller"
        | "cashlarger" | "cashsmaller" | "xid8_larger" | "xid8_smaller" => {
            if args.is_empty() {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            // v7.39 (round 641) — GREATEST / LEAST need an ordering, and a
            // transaction id has none: PG answers "could not identify a
            // comparison function for type xid". It has to be refused HERE
            // rather than by dropping xid's arm from the shared comparator,
            // because that comparator swallows a failed comparison into
            // `Ordering::Equal` — which would turn the refusal into a
            // silently wrong answer, the exact failure round 511 fixed.
            if args.iter().any(|v| matches!(v, Value::Xid(_))) {
                return Err(EvalError::TypeMismatch {
                    detail: "could not identify a comparison function for type xid".into(),
                });
            }
            // v7.39 (round 400) — MySQL GREATEST/LEAST return NULL if ANY
            // argument is NULL; PG ignores NULLs and returns the greatest /
            // least non-null one. The internal `*_larger` / `*_smaller`
            // catalog functions keep PG semantics.
            if ctx.mysql_dialect
                && (name.eq_ignore_ascii_case("greatest") || name.eq_ignore_ascii_case("least"))
                && args.iter().any(|v| matches!(v, Value::Null))
            {
                return Ok(Value::Null);
            }
            // PG coerces every GREATEST/LEAST arg to a common type; an
            // unknown-type string literal takes a sibling typed arg's type.
            // Without this, `greatest(time, '14:00')` compared Time vs Text,
            // fell to the value_cmp fallback, and kept the first arg.
            let target = args.iter().find_map(|v| match v.data_type() {
                Some(spg_storage::DataType::Text) | None => None,
                dt => dt,
            });
            let is_greatest = name.eq_ignore_ascii_case("greatest")
                || name.ends_with("larger");
            // v7.39 (round 610-series) — `least(id, 0)` over a plain INTEGER
            // column allocated FOUR times a row: a `Vec` of references to the
            // non-NULL args, a second `Vec` holding an owned clone of every
            // one of them, and a `Vec` of their types — for an answer that is
            // one of the arguments. Nothing needs the heap unless a text
            // argument has to be coerced to a sibling's type, so that case
            // keeps the owned pass and everything else compares in place and
            // clones the winner alone.
            let coercing = target.is_some()
                && args
                    .iter()
                    .any(|v| matches!(v, Value::Text(_)));
            let mut tbuf = [spg_storage::DataType::Int; 8];
            let mut ntypes = 0usize;
            let mut spill: alloc::vec::Vec<spg_storage::DataType> = alloc::vec::Vec::new();
            let mut note_type = |t: spg_storage::DataType,
                                 ntypes: &mut usize,
                                 tbuf: &mut [spg_storage::DataType; 8],
                                 spill: &mut alloc::vec::Vec<spg_storage::DataType>| {
                if *ntypes < tbuf.len() {
                    tbuf[*ntypes] = t;
                    *ntypes += 1;
                } else {
                    spill.push(t);
                }
            };
            let best: Value<'static> = if coercing {
                let non_null: alloc::vec::Vec<Value<'static>> = args
                    .iter()
                    .filter(|v| !matches!(v, Value::Null))
                    .map(|v| {
                        if let (Value::Text(s), Some(dt)) = (v, target) {
                            crate::conversions::coerce_value(Value::text(s.as_ref()), dt, "", 0)
                                .unwrap_or_else(|_| v.clone().into_owned())
                        } else {
                            v.clone().into_owned()
                        }
                    })
                    .collect();
                if non_null.is_empty() {
                    return Ok(Value::Null);
                }
                for v in &non_null {
                    if let Some(t) = v.data_type() {
                        note_type(t, &mut ntypes, &mut tbuf, &mut spill);
                    }
                }
                let mut best = non_null[0].clone();
                for v in &non_null[1..] {
                    let ord = value_cmp_for_min_max(&best, v, ctx.mysql_dialect);
                    let take = if is_greatest {
                        ord == core::cmp::Ordering::Less
                    } else {
                        ord == core::cmp::Ordering::Greater
                    };
                    if take {
                        best = v.clone();
                    }
                }
                best
            } else {
                let mut best: Option<&Value> = None;
                for v in args {
                    if matches!(v, Value::Null) {
                        continue;
                    }
                    if let Some(t) = v.data_type() {
                        note_type(t, &mut ntypes, &mut tbuf, &mut spill);
                    }
                    match best {
                        None => best = Some(v),
                        Some(b) => {
                            let ord = value_cmp_for_min_max(b, v, ctx.mysql_dialect);
                            let take = if is_greatest {
                                ord == core::cmp::Ordering::Less
                            } else {
                                ord == core::cmp::Ordering::Greater
                            };
                            if take {
                                best = Some(v);
                            }
                        }
                    }
                }
                let Some(best) = best else {
                    return Ok(Value::Null);
                };
                best.clone().into_owned()
            };
            // v7.38 (read01) — widen the winner to the PG common type of all
            // args so `GREATEST(3, 2.5)` is numeric 3, not integer 3 (matching
            // `pg_typeof` and downstream numeric division).
            if spill.is_empty() {
                return Ok(super::widen_to_common(best, &tbuf[..ntypes]));
            }
            let mut types: alloc::vec::Vec<spg_storage::DataType> = tbuf[..ntypes].to_vec();
            types.append(&mut spill);
            Ok(super::widen_to_common(best, &types))
        }
        // MySQL `ifnull(a, b)` — alias for coalesce(a, b).
        // Used by every ORM with a MySQL target (Hibernate /
        // Laravel / Sequelize).
        // MySQL locate(substr, str[, pos]) — 1-based char position,
        // 0 when absent. NOTE the MySQL argument order (needle
        // first), the reverse of PG's strpos.
        "locate" => {
            if !(2..=3).contains(&args.len()) {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("locate"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) || matches!(args[1], Value::Null) {
                return Ok(Value::Null);
            }
            let m = ctx.mysql_dialect;
            let (needle, hay) = match (mysql_str_arg(&args[0], m), mysql_str_arg(&args[1], m)) {
                (Some(n), Some(h)) => (n, h),
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "locate() takes TEXT args".into(),
                    });
                }
            };
            let (needle, hay) = (needle.as_ref(), hay.as_ref());
            let start = match args.get(2) {
                None => 1i64,
                Some(Value::Null) => return Ok(Value::Null),
                Some(Value::Int(n)) => i64::from(*n),
                Some(Value::BigInt(n)) => *n,
                Some(Value::SmallInt(n)) => i64::from(*n),
                Some(other) => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "locate() pos must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if start < 1 {
                return Ok(Value::Int(0));
            }
            // Skip (start-1) chars, search, report 1-based char pos.
            let skip = (start - 1) as usize;
            let char_offset: usize = hay.chars().take(skip).map(char::len_utf8).sum();
            if char_offset > hay.len() {
                return Ok(Value::Int(0));
            }
            match hay[char_offset..].find(needle) {
                Some(byte_pos) => {
                    let chars_before =
                        hay[..char_offset + byte_pos].chars().count();
                    Ok(Value::Int(chars_before as i32 + 1))
                }
                None => Ok(Value::Int(0)),
            }
        }
        // MySQL instr(str, substr) — same as locate with swapped args.
        "instr" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("instr"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) || matches!(args[1], Value::Null) {
                return Ok(Value::Null);
            }
            let m = ctx.mysql_dialect;
            match (mysql_str_arg(&args[0], m), mysql_str_arg(&args[1], m)) {
                (Some(hay), Some(needle)) => match hay.as_ref().find(needle.as_ref()) {
                    Some(byte_pos) => {
                        Ok(Value::Int(hay.as_ref()[..byte_pos].chars().count() as i32 + 1))
                    }
                    None => Ok(Value::Int(0)),
                },
                _ => Err(EvalError::TypeMismatch {
                    detail: "instr() takes 2 TEXT args".into(),
                }),
            }
        }
        // MySQL substring_index(str, delim, count) — everything
        // before the count-th delimiter; negative count = from the
        // right.
        "substring_index" => {
            if args.len() != 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("substring_index"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) || matches!(args[1], Value::Null) {
                return Ok(Value::Null);
            }
            let m = ctx.mysql_dialect;
            let (s, delim) = match (mysql_str_arg(&args[0], m), mysql_str_arg(&args[1], m)) {
                (Some(s), Some(d)) => (s, d),
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "substring_index() takes TEXT args".into(),
                    });
                }
            };
            let (s, delim) = (s.as_ref(), delim.as_ref());
            let count = match &args[2] {
                Value::Null => return Ok(Value::Null),
                Value::Int(n) => i64::from(*n),
                Value::BigInt(n) => *n,
                Value::SmallInt(n) => i64::from(*n),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "substring_index() count must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if count == 0 || delim.is_empty() {
                return Ok(Value::text::<String>(String::new()));
            }
            if count > 0 {
                let mut pos = 0usize;
                let mut found = 0i64;
                while let Some(p) = s[pos..].find(delim) {
                    found += 1;
                    if found == count {
                        return Ok(Value::text(s[..pos + p].to_string()));
                    }
                    pos += p + delim.len();
                }
                Ok(Value::text(s.to_string()))
            } else {
                let want = -count;
                let positions: alloc::vec::Vec<usize> = {
                    let mut v = alloc::vec::Vec::new();
                    let mut pos = 0usize;
                    while let Some(p) = s[pos..].find(delim) {
                        v.push(pos + p);
                        pos += p + delim.len();
                    }
                    v
                };
                if (positions.len() as i64) < want {
                    Ok(Value::text(s.to_string()))
                } else {
                    let idx = positions[positions.len() - want as usize];
                    Ok(Value::text(s[idx + delim.len()..].to_string()))
                }
            }
        }
        // MySQL find_in_set(str, strlist) — 1-based index of str in
        // a comma-separated list, 0 when absent.
        "find_in_set" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("find_in_set"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) || matches!(args[1], Value::Null) {
                return Ok(Value::Null);
            }
            let m = ctx.mysql_dialect;
            match (mysql_str_arg(&args[0], m), mysql_str_arg(&args[1], m)) {
                (Some(needle), Some(list)) => {
                    if list.as_ref().is_empty() {
                        return Ok(Value::Int(0));
                    }
                    for (i, item) in list.as_ref().split(',').enumerate() {
                        if item == needle.as_ref() {
                            return Ok(Value::Int(i as i32 + 1));
                        }
                    }
                    Ok(Value::Int(0))
                }
                _ => Err(EvalError::TypeMismatch {
                    detail: "find_in_set() takes 2 TEXT args".into(),
                }),
            }
        }
        // MySQL elt(n, a, b, ...) — the n-th string argument
        // (1-based); NULL when out of range.
        "elt" => {
            if args.len() < 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("elt"), types: arg_type_list(args) });
            }
            let n = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Int(n) => i64::from(*n),
                Value::BigInt(n) => *n,
                Value::SmallInt(n) => i64::from(*n),
                // MySQL rounds a fractional index (ELT(1.9, …) picks the 2nd,
                // ELT(2.5, …) the 3rd — round half away from zero).
                other if ctx.mysql_dialect => match value_to_f64(other) {
                    Some(x) => super::math::f64_round_half_away(x) as i64,
                    None => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "elt() index must be integer, got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                },
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "elt() index must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if n < 1 || (n as usize) >= args.len() {
                return Ok(Value::Null);
            }
            Ok(args[n as usize].clone().into_owned())
        }
        // MySQL field(str, a, b, ...) — 1-based index of str among
        // the rest; 0 when absent or str is NULL.
        "field" => {
            if args.len() < 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("field"), types: arg_type_list(args) });
            }
            // A NULL search value never matches.
            if matches!(args[0], Value::Null) {
                return Ok(Value::Int(0));
            }
            // MySQL: when every argument is a string they compare as strings;
            // if any is a number they all compare as DOUBLE (`FIELD(2,'a','2')`
            // is 2). PG keeps the byte-exact string form and errors on a
            // non-text search value.
            let all_text = args.iter().all(|v| matches!(v, Value::Text(_) | Value::Null));
            if all_text {
                let Value::Text(needle) = &args[0] else {
                    unreachable!("all_text guarantees Text");
                };
                for (i, candidate) in args[1..].iter().enumerate() {
                    if let Value::Text(c) = candidate {
                        if c.as_ref() == needle.as_ref() {
                            return Ok(Value::Int(i as i32 + 1));
                        }
                    }
                }
                return Ok(Value::Int(0));
            }
            if ctx.mysql_dialect {
                if let Some(needle) = mysql_field_f64(&args[0]) {
                    for (i, candidate) in args[1..].iter().enumerate() {
                        if let Some(c) = mysql_field_f64(candidate) {
                            if c == needle {
                                return Ok(Value::Int(i as i32 + 1));
                            }
                        }
                    }
                    return Ok(Value::Int(0));
                }
            }
            Err(EvalError::TypeMismatch {
                detail: alloc::format!(
                    "field() needs text, got {}",
                    crate::conversions::pg_type_name_for_error_opt(args[0].data_type())
                ),
            })
        }
        // MySQL interval(N, N1, N2, …) — the count of leading list values
        // that are ≤ N (a binary-search index into an ascending list): 0 when
        // N < N1, k when Nk ≤ N < N(k+1). A NULL search value returns -1; a
        // NULL list element sorts below N (counted). Numbers compare as
        // doubles, strings via their leading-numeric prefix.
        "interval" if ctx.mysql_dialect => {
            if args.len() < 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("interval"), types: arg_type_list(args) });
            }
            let n = match mysql_field_f64(&args[0]) {
                None => return Ok(Value::Int(-1)),
                Some(x) => x,
            };
            let mut count = 0i32;
            for e in &args[1..] {
                let below = match e {
                    Value::Null => true,
                    _ => mysql_field_f64(e).is_some_and(|ev| n >= ev),
                };
                if below {
                    count += 1;
                } else {
                    break;
                }
            }
            Ok(Value::Int(count))
        }
        // MySQL space(n) — a string of n spaces.
        "space" => {
            let n = match args.first() {
                Some(Value::Null) | None => return Ok(Value::Null),
                Some(Value::Int(n)) => i64::from(*n),
                Some(Value::BigInt(n)) => *n,
                Some(Value::SmallInt(n)) => i64::from(*n),
                Some(other) => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "space() needs integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if n <= 0 {
                return Ok(Value::text::<String>(String::new()));
            }
            if n > 1_000_000 {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "space(): {n} exceeds the 1MB result cap"
                    ),
                });
            }
            Ok(Value::text(" ".repeat(n as usize)))
        }
        "ifnull" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("ifnull"), types: arg_type_list(args) });
            }
            for v in args {
                if !matches!(v, Value::Null) {
                    return Ok(v.clone().into_owned());
                }
            }
            Ok(Value::Null)
        }
        // v7.40.0 — MySQL's `ANY_VALUE(x)` outside an aggregating query.
        //
        // It is not an aggregate there (MySQL documents it as a function
        // that suppresses the ONLY_FULL_GROUP_BY rejection), so a
        // statement whose only aggregate call is this one runs row by
        // row and reaches here. Measured on 9.7.2: `SELECT ANY_VALUE(x)
        // FROM t` over two rows answers two rows. On PostgreSQL 18.6 it
        // is a true aggregate and answers one, which is the path this
        // arm is never reached on.
        "any_value" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity {
                    name: alloc::string::String::from("any_value"),
                    types: arg_type_list(args),
                });
            }
            Ok(args[0].clone().into_owned())
        }
        // v7.40.0 — MySQL `ISNULL(expr)`: 1 when the argument is NULL,
        // 0 otherwise. It is not `IS NULL` spelled as a call — it takes
        // one argument and returns an integer, which is what a query
        // written against MySQL expects to compare and to SUM.
        "isnull" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity {
                    name: alloc::string::String::from("isnull"),
                    types: arg_type_list(args),
                });
            }
            Ok(Value::Int(i32::from(matches!(args[0], Value::Null))))
        }
        // MySQL `if(cond, then, else)` — alias for CASE WHEN.
        // NULL condition → else branch (MySQL semantic).
        // Integer condition: nonzero is true.
        "if" => {
            if args.len() != 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("if"), types: arg_type_list(args) });
            }
            let truthy = match &args[0] {
                Value::Null => false,
                Value::Bool(b) => *b,
                Value::SmallInt(n) => *n != 0,
                Value::Int(n) => *n != 0,
                Value::BigInt(n) => *n != 0,
                Value::Float(x) => *x != 0.0,
                Value::Text(s) => !s.is_empty() && s != "0",
                _ => true,
            };
            if truthy {
                Ok(args[1].clone().into_owned())
            } else {
                Ok(args[2].clone().into_owned())
            }
        }
        "nullif" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("nullif"), types: arg_type_list(args) });
            }
            match (&args[0], &args[1]) {
                (Value::Null, _) => Ok(Value::Null),
                (a, Value::Null) => Ok(a.clone().into_owned()),
                (a, b) => {
                    // v7.39 (round 238) — NULLIF is `=` under the hood, so it
                    // inherits `=`'s operator resolution: PG refuses
                    // `nullif(1, 'a'::text)` rather than answering 1.
                    super::binop::require_comparable(
                        spg_sql::ast::BinOp::Eq,
                        a,
                        b,
                    )?;
                    // Use value_cmp (already defined as Ord-like
                    // function in lib.rs) — but it's not accessible
                    // here. Fall back to direct equality.
                    if values_equal_for_nullif(a, b) {
                        Ok(Value::Null)
                    } else {
                        // v7.38 (read01) — the NULLIF result is PG's common
                        // type of both args (`NULLIF(1, 2.5)` → numeric 1).
                        // v7.39 (round 609) — a two-element stack buffer.
                        // The Vec this replaces was built for every row.
                        let mut tbuf = [spg_storage::DataType::Int; 2];
                        let mut n = 0usize;
                        for v in [a, b] {
                            if let Some(t) = v.data_type() {
                                tbuf[n] = t;
                                n += 1;
                            }
                        }
                        Ok(super::widen_to_common(
                            a.clone().into_owned(),
                            &tbuf[..n],
                        ))
                    }
                }
            }
        }
        // "truncate" is the MySQL name for 2-arg trunc.
        "trunc" | "truncate" => {
            match args.len() {
                1 => match &args[0] {
                    Value::Null => Ok(Value::Null),
                    Value::SmallInt(_) | Value::Int(_) | Value::BigInt(_) => {
                        Ok(args[0].clone().into_owned())
                    }
                    Value::Float(x) => Ok(Value::Float(f64_trunc(*x))),
                    Value::Numeric { scaled, scale, .. } => {
                        let factor = pow10_i128(*scale);
                        // Truncate toward zero — sign-preserving division.
                        // PG `trunc(numeric)` (1-arg) yields scale 0.
                        let q = scaled / factor;
                        Ok(Value::Numeric {
                            scaled: q,
                            scale: 0,
                         kind: spg_storage::NumericKind::Finite })
                    }
                    // PG `trunc(macaddr)` zeros the last 3 bytes (clears the
                    // device-specific part, keeping the manufacturer prefix).
                    Value::Macaddr(m) => {
                        let mut out = *m;
                        out[3] = 0;
                        out[4] = 0;
                        out[5] = 0;
                        Ok(Value::Macaddr(out))
                    }
                    other => Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "trunc() needs numeric, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                },
                2 => {
                    if args.iter().any(|v| matches!(v, Value::Null)) {
                        return Ok(Value::Null);
                    }
                    let n = match &args[1] {
                        Value::SmallInt(x) => i32::from(*x),
                        Value::Int(x) => *x,
                        Value::BigInt(x) => {
                            i32::try_from(*x).map_err(|_| EvalError::TypeMismatch {
                                detail: "trunc(): scale must fit in i32".into(),
                            })?
                        }
                        other => {
                            return Err(EvalError::TypeMismatch {
                                detail: alloc::format!(
                                    "trunc(): scale must be integer, got {}",
                                    crate::conversions::pg_type_name_for_error_opt(other.data_type())
                                ),
                            });
                        }
                    };
                    // v7.38 (read01) — trunc(numeric, n) returns NUMERIC in PG
                    // (there is no double-precision 2-arg trunc), so keep the exact
                    // decimal rather than routing through f64 (which loses
                    // precision past ~15 significant digits). Truncate toward zero
                    // on the integer mantissa; i128 division already truncates.
                    // v7.39 (read01 round 99) — an integer argument is the
                    // `trunc(numeric, int)` overload (implicit int→numeric cast),
                    // so treat it as a scale-0 mantissa here rather than the f64
                    // path.
                    let numeric_input: Option<(i128, u16)> = match &args[0] {
                        Value::Numeric { scaled, scale, .. } => Some((*scaled, *scale)),
                        Value::SmallInt(v) => Some((i128::from(*v), 0)),
                        Value::Int(v) => Some((i128::from(*v), 0)),
                        Value::BigInt(v) => Some((i128::from(*v), 0)),
                        _ => None,
                    };
                    if let Some((scaled, scale)) = numeric_input {
                        let cur = i32::from(scale);
                        if (0..=38).contains(&n) {
                            #[allow(clippy::cast_sign_loss)]
                            let out = if n >= cur {
                                scaled.checked_mul(pow10_i128((n - cur) as u16)).map(|m| {
                                    Value::Numeric { scaled: m, scale: n as u16 , kind: spg_storage::NumericKind::Finite }
                                })
                            } else {
                                let factor = pow10_i128((cur - n) as u16);
                                Some(Value::Numeric {
                                    scaled: scaled / factor,
                                    scale: n as u16,
                                 kind: spg_storage::NumericKind::Finite })
                            };
                            if let Some(v) = out {
                                return Ok(v);
                            }
                        } else if (39..=i32::from(u16::MAX)).contains(&n) {
                            // v7.39 (round 271) — a target scale past what
                            // i128 can carry stays NUMERIC in PG; SPG fell
                            // through to the f64 tail below and handed back
                            // double precision. With scale widened to u16
                            // this is reachable, so route it through the
                            // arbitrary-precision form.
                            #[allow(clippy::cast_sign_loss)]
                            let widened = spg_storage::bignum::BigNumeric::from_i128(scaled, scale)
                                .round_to(n as u16);
                            return Ok(crate::eval::binop::bignum_to_value(widened));
                        } else if n < 0 && -n <= 38 && cur - n <= 38 {
                            // v7.39 (read01 round 99) — a NEGATIVE target scale
                            // stays NUMERIC in PG (`trunc(1234.5678, -2)` → numeric
                            // `1200`); SPG used to fall through to f64 and hand back
                            // `double precision`. Truncate the mantissa toward zero
                            // to the 10^|n| place (i128 division truncates), then
                            // rescale to scale 0.
                            #[allow(clippy::cast_sign_loss)]
                            let drop = (cur - n) as u8;
                            let q = scaled / pow10_i128(u16::from(drop));
                            #[allow(clippy::cast_sign_loss)]
                            if let Some(mag) = q.checked_mul(pow10_i128((-n) as u16)) {
                                return Ok(Value::Numeric {
                                    scaled: mag,
                                    scale: 0,
                                    kind: spg_storage::NumericKind::Finite,
                                });
                            }
                        }
                    }
                    let x = match &args[0] {
                        Value::SmallInt(v) => f64::from(*v),
                        Value::Int(v) => f64::from(*v),
                        Value::BigInt(v) => *v as f64,
                        Value::Float(v) => *v,
                        Value::Numeric { scaled, scale, .. } => {
                            (*scaled as f64) / f64_powi(10.0, i32::from(*scale))
                        }
                        other => {
                            return Err(EvalError::TypeMismatch {
                                detail: alloc::format!(
                                    "trunc() needs numeric x, got {}",
                                    crate::conversions::pg_type_name_for_error_opt(other.data_type())
                                ),
                            });
                        }
                    };
                    let result = if n >= 0 {
                        let factor = f64_powi(10.0, n);
                        f64_trunc(x * factor) / factor
                    } else {
                        let factor = f64_powi(10.0, -n);
                        f64_trunc(x / factor) * factor
                    };
                    Ok(Value::Float(result))
                }
                _ => Err(EvalError::WrongArity { name: alloc::string::String::from("trunc"), types: arg_type_list(args) }),
            }
        }
        "round" => {
            match args.len() {
                1 => match &args[0] {
                    Value::Null => Ok(Value::Null),
                    Value::SmallInt(_) | Value::Int(_) | Value::BigInt(_) => {
                        Ok(args[0].clone().into_owned())
                    }
                    // v7.38 (read01) — PG rounds `double precision` half-to-even
                    // (round(2.5::float8)=2). Now that a bare `2.5` is a NUMERIC
                    // literal (routed through the half-away numeric arm below), a
                    // genuine Float here is an explicit double, so banker's rounding
                    // is correct and no longer clashes with `round(2.5)=3`.
                    Value::Float(x) => Ok(Value::Float(super::math::f64_round_half_even(*x))),
                    Value::Numeric { scaled, scale, .. } => {
                        let factor = pow10_i128(*scale);
                        // Half-away-from-zero on the magnitude, then
                        // restore the sign — div_euclid alone rounds
                        // toward -inf and mishandles negatives
                        // (round(-2.5) must be -3, not -2).
                        let neg = *scaled < 0;
                        let abs = scaled.unsigned_abs() as i128;
                        let q = abs / factor;
                        let r = abs % factor;
                        let mag = if 2 * r >= factor { q + 1 } else { q };
                        // PG `round(numeric)` (1-arg) yields scale 0.
                        Ok(Value::Numeric {
                            scaled: if neg { -mag } else { mag },
                            scale: 0,
                         kind: spg_storage::NumericKind::Finite })
                    }
                    other => Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "round() needs numeric, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                },
                2 => {
                    if args.iter().any(|v| matches!(v, Value::Null)) {
                        return Ok(Value::Null);
                    }
                    let n = match &args[1] {
                        Value::SmallInt(x) => i32::from(*x),
                        Value::Int(x) => *x,
                        Value::BigInt(x) => {
                            i32::try_from(*x).map_err(|_| EvalError::TypeMismatch {
                                detail: "round(): scale must fit in i32".into(),
                            })?
                        }
                        other => {
                            return Err(EvalError::TypeMismatch {
                                detail: alloc::format!(
                                    "round(): scale must be integer, got {}",
                                    crate::conversions::pg_type_name_for_error_opt(other.data_type())
                                ),
                            });
                        }
                    };
                    // Exact NUMERIC rounding for a non-negative target scale:
                    // going through f64 corrupts values like
                    // `round(1.255::numeric, 2)` (1.255 has no exact f64, so it
                    // lands at 1.25 instead of PG's 1.26). Do half-away-from-zero
                    // on the integer mantissa. Negative target scales fall
                    // through to the f64 path below (existing behaviour).
                    // v7.39 (read01 round 98) — an integer argument is the
                    // `round(numeric, int)` overload with an implicit int→numeric
                    // cast (PG returns numeric), so treat it as a scale-0
                    // mantissa here rather than letting it reach the f64 path.
                    let numeric_input: Option<(i128, u16)> = match &args[0] {
                        Value::Numeric { scaled, scale, .. } => Some((*scaled, *scale)),
                        Value::SmallInt(v) => Some((i128::from(*v), 0)),
                        Value::Int(v) => Some((i128::from(*v), 0)),
                        Value::BigInt(v) => Some((i128::from(*v), 0)),
                        _ => None,
                    };
                    if let Some((scaled, scale)) = numeric_input {
                        let cur = i32::from(scale);
                        if (0..=38).contains(&n) {
                            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                            let out = if n >= cur {
                                scaled.checked_mul(pow10_i128((n - cur) as u16)).map(|m| {
                                    Value::Numeric { scaled: m, scale: n as u16 , kind: spg_storage::NumericKind::Finite }
                                })
                            } else {
                                let factor = pow10_i128((cur - n) as u16);
                                let neg = scaled < 0;
                                let abs = scaled.unsigned_abs() as i128;
                                let q = abs / factor;
                                let r = abs % factor;
                                let mag = if 2 * r >= factor { q + 1 } else { q };
                                Some(Value::Numeric {
                                    scaled: if neg { -mag } else { mag },
                                    scale: n as u16,
                                 kind: spg_storage::NumericKind::Finite })
                            };
                            if let Some(v) = out {
                                return Ok(v);
                            }
                        } else if (39..=i32::from(u16::MAX)).contains(&n) {
                            // v7.39 (round 271) — as in trunc above: a target
                            // scale past what i128 can carry stays NUMERIC in
                            // PG, and used to fall through to the f64 tail.
                            #[allow(clippy::cast_sign_loss)]
                            let widened = spg_storage::bignum::BigNumeric::from_i128(scaled, scale)
                                .round_to(n as u16);
                            return Ok(crate::eval::binop::bignum_to_value(widened));
                        } else if n < 0 && -n <= 38 && cur - n <= 38 {
                            // v7.39 (read01 round 98) — a NEGATIVE target scale
                            // (round to tens / hundreds / …) stays NUMERIC in PG
                            // (`round(1234.5678, -2)` → numeric `1200`); SPG used
                            // to drop through to the f64 path and hand back
                            // `double precision`. Round the mantissa to the
                            // 10^|n| place exactly, then rescale to scale 0.
                            #[allow(clippy::cast_sign_loss)]
                            let drop = (cur - n) as u8;
                            let factor = pow10_i128(u16::from(drop));
                            let neg = scaled < 0;
                            let abs = scaled.unsigned_abs() as i128;
                            let q = abs / factor;
                            let r = abs % factor;
                            let units = if 2 * r >= factor { q + 1 } else { q };
                            #[allow(clippy::cast_sign_loss)]
                            if let Some(mag) = units.checked_mul(pow10_i128((-n) as u16)) {
                                return Ok(Value::Numeric {
                                    scaled: if neg { -mag } else { mag },
                                    scale: 0,
                                    kind: spg_storage::NumericKind::Finite,
                                });
                            }
                        }
                    }
                    // Convert input to f64 for arithmetic
                    // simplicity (PG does NUMERIC math here but
                    // SPG's f64 path matches the dominant
                    // customer expectation for round(N, scale)
                    // patterns).
                    let x = match &args[0] {
                        Value::SmallInt(v) => f64::from(*v),
                        Value::Int(v) => f64::from(*v),
                        Value::BigInt(v) => *v as f64,
                        Value::Float(v) => *v,
                        Value::Numeric { scaled, scale, .. } => {
                            (*scaled as f64) / f64_powi(10.0, i32::from(*scale))
                        }
                        other => {
                            return Err(EvalError::TypeMismatch {
                                detail: alloc::format!(
                                    "round() needs numeric x, got {}",
                                    crate::conversions::pg_type_name_for_error_opt(other.data_type())
                                ),
                            });
                        }
                    };
                    // Avoid float precision drift from the
                    // 10^(-k) reciprocal — for n<0 work with the
                    // positive-exponent form: round(x / 10^|n|) *
                    // 10^|n|.
                    let result = if n >= 0 {
                        let factor = f64_powi(10.0, n);
                        f64_round_half_away(x * factor) / factor
                    } else {
                        let factor = f64_powi(10.0, -n);
                        f64_round_half_away(x / factor) * factor
                    };
                    Ok(Value::Float(result))
                }
                _ => Err(EvalError::WrongArity { name: alloc::string::String::from("round"), types: arg_type_list(args) }),
            }
        }
        "ceil" | "ceiling" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.38 (read01) — PG's ceil/floor over an integer resolve to
                // the float8 overload (`pg_typeof(ceil(2))` = double precision).
                Value::SmallInt(n) => Ok(Value::Float(f64::from(*n))),
                Value::Int(n) => Ok(Value::Float(f64::from(*n))),
                #[allow(clippy::cast_precision_loss)]
                Value::BigInt(n) => Ok(Value::Float(*n as f64)),
                Value::Float(x) => Ok(Value::Float(f64_ceil(*x))),
                Value::Numeric { scaled, scale, .. } => {
                    let factor = pow10_i128(*scale);
                    let q = scaled.div_euclid(factor);
                    let r = scaled.rem_euclid(factor);
                    let result = if r == 0 { q } else { q + 1 };
                    // PG `ceil(numeric)` yields scale 0.
                    Ok(Value::Numeric {
                        scaled: result,
                        scale: 0,
                     kind: spg_storage::NumericKind::Finite })
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!("ceil() needs numeric, got {}", crate::conversions::pg_type_name_for_error_opt(other.data_type())),
                }),
            }
        }
        "floor" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("floor"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.38 (read01) — see ceil: an integer argument is double in PG.
                Value::SmallInt(n) => Ok(Value::Float(f64::from(*n))),
                Value::Int(n) => Ok(Value::Float(f64::from(*n))),
                #[allow(clippy::cast_precision_loss)]
                Value::BigInt(n) => Ok(Value::Float(*n as f64)),
                Value::Float(x) => Ok(Value::Float(f64_floor(*x))),
                Value::Numeric { scaled, scale, .. } => {
                    let factor = pow10_i128(*scale);
                    let q = scaled.div_euclid(factor);
                    // div_euclid rounds toward -infinity which is
                    // exactly the floor semantic — perfect for
                    // negative values. PG `floor(numeric)` yields scale 0.
                    Ok(Value::Numeric {
                        scaled: q,
                        scale: 0,
                     kind: spg_storage::NumericKind::Finite })
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!("floor() needs numeric, got {}", crate::conversions::pg_type_name_for_error_opt(other.data_type())),
                }),
            }
        }
        "left" => string_left_right(args, true, "left", ctx.mysql_dialect),
        "right" => string_left_right(args, false, "right", ctx.mysql_dialect),
        "strpos" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("strpos"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            // PG `POSITION(bit IN bit)` — bit-level search (MSB-first), 1-based.
            // Must precede any text/byte fallback: the MSB-packed byte forms
            // would otherwise mis-match (B'11'=[0xC0] not found in B'0110'=[0x60]).
            if let (
                Value::BitString { nbits: h_nbits, bytes: h_bytes },
                Value::BitString { nbits: n_nbits, bytes: n_bytes },
            ) = (&args[0], &args[1])
            {
                if *n_nbits == 0 {
                    return Ok(Value::Int(1));
                }
                if n_nbits > h_nbits {
                    return Ok(Value::Int(0));
                }
                let bit_at = |bytes: &[u8], i: usize| -> u8 { (bytes[i / 8] >> (7 - i % 8)) & 1 };
                let (hn, nn) = (*h_nbits as usize, *n_nbits as usize);
                for start in 0..=(hn - nn) {
                    if (0..nn).all(|j| bit_at(h_bytes, start + j) == bit_at(n_bytes, j)) {
                        return Ok(Value::Int(i32::try_from(start + 1).unwrap_or(i32::MAX)));
                    }
                }
                return Ok(Value::Int(0));
            }
            // PG `POSITION(bytea IN bytea)` lowers here as strpos(str, sub);
            // it is a byte-level search, not a rendered-text search.
            if let (Value::Bytes(haystack), Value::Bytes(needle)) = (&args[0], &args[1]) {
                if needle.is_empty() {
                    return Ok(Value::Int(1));
                }
                if needle.len() > haystack.len() {
                    return Ok(Value::Int(0));
                }
                for i in 0..=haystack.len() - needle.len() {
                    if &haystack[i..i + needle.len()] == needle.as_ref() {
                        return Ok(Value::Int(i32::try_from(i + 1).unwrap_or(i32::MAX)));
                    }
                }
                return Ok(Value::Int(0));
            }
            // v7.39 (round 608) — search the bytes and convert the hit's byte
            // offset to a CHARACTER offset, which is what PG reports. The two
            // `Vec<char>` this replaces cost four bytes per character of both
            // operands, on top of copying each operand into a `String` first:
            // a function that returns an integer allocated 5.5 times a row.
            // `str::find` only ever reports a char-boundary offset, so the
            // prefix count below is exact for multi-byte text too.
            let haystack = crate::eval::strings::value_to_format_text_ref(&args[0]);
            let needle = crate::eval::strings::value_to_format_text_ref(&args[1]);
            if needle.is_empty() {
                return Ok(Value::Int(1));
            }
            match haystack.find(needle.as_ref()) {
                Some(byte_off) => {
                    let chars_before = haystack[..byte_off].chars().count();
                    Ok(Value::Int(
                        i32::try_from(chars_before + 1).unwrap_or(i32::MAX),
                    ))
                }
                None => Ok(Value::Int(0)),
            }
        }
        // v7.37.17 (17.6 siblings) — PG 18 casefold(text): Unicode
        // case folding for caseless matching. Rust's char-level
        // to_lowercase applies the full Unicode lowercase mapping
        // (ß → ss requires the special foldings which str::
        // to_lowercase also handles).
        "casefold" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("casefold"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.39 (round 521) — case FOLDING is not lowercasing, and
                // `str::to_lowercase` is the wrong tool twice over. It applies
                // Greek's final-sigma rule, so `casefold('ΣΟΦΟΣ')` came back
                // `σοφος` where PG gives `σοφοσ` — folding is position-blind
                // on purpose, because its whole job is to make two spellings
                // of the same word compare equal. And it expands `İ` to `i`
                // plus a combining dot, where PG folds it to plain `i`.
                // Both measured off PG18.
                Value::Text(s) => Ok(Value::text(
                    s.chars()
                        .flat_map(|c| {
                            if c == '\u{0130}' {
                                alloc::vec!['i']
                            } else {
                                c.to_lowercase().collect::<alloc::vec::Vec<char>>()
                            }
                        })
                        .collect::<alloc::string::String>(),
                )),
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "casefold() needs text, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        "lpad" => string_pad(args, true, "lpad"),
        "rpad" => string_pad(args, false, "rpad"),
        // v7.37.17 (17.6 siblings) — PG reverse(text) inverts the
        // char sequence. Multi-byte-safe via chars() iterator.
        "reverse" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("reverse"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Text(s) => {
                    let reversed: alloc::string::String = s.chars().rev().collect();
                    Ok(Value::text(reversed))
                }
                // v7.39 (read01 varlena.c part 2) — reverse(bytea) reverses
                // the byte order.
                Value::Bytes(b) => {
                    let mut out = b.to_vec();
                    out.reverse();
                    Ok(Value::Bytes(out.into()))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "reverse() needs text, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        "repeat" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("repeat"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let s = value_to_format_text(&args[0]);
            let n = match &args[1] {
                Value::SmallInt(x) => i64::from(*x),
                Value::Int(x) => i64::from(*x),
                Value::BigInt(x) => *x,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "repeat(): n must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if n <= 0 {
                return Ok(Value::text(String::new()));
            }
            // Safety cap so a runaway argument doesn't allocate
            // terabytes. PG itself enforces a similar cap via
            // work_mem; SPG inherits a defensive 64MiB cap.
            const MAX_REPEAT_BYTES: usize = 64 * 1024 * 1024;
            let needed =
                s.len()
                    .checked_mul(n as usize)
                    .ok_or_else(|| EvalError::TypeMismatch {
                        detail: "repeat(): result size overflows usize".into(),
                    })?;
            if needed > MAX_REPEAT_BYTES {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "repeat(): result would exceed {MAX_REPEAT_BYTES} bytes"
                    ),
                });
            }
            Ok(Value::text(s.repeat(n as usize)))
        }
        "split_part" => {
            if args.len() != 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("split_part"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            // v7.39 (round 608) — borrowed: both are only read.
            let s = crate::eval::strings::value_to_format_text_ref(&args[0]);
            let delim = crate::eval::strings::value_to_format_text_ref(&args[1]);
            let n = match &args[2] {
                Value::SmallInt(x) => i64::from(*x),
                Value::Int(x) => i64::from(*x),
                Value::BigInt(x) => *x,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "split_part(): n must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if n == 0 {
                return Err(EvalError::TypeMismatch {
                    detail: "field position must not be zero".into(),
                });
            }
            // v7.39 (read01 varlena.c) — an empty delimiter means the
            // whole string is field 1 (or -1); other fields are ''.
            if delim.is_empty() {
                return Ok(Value::text(if n == 1 || n == -1 {
                    s.clone().into_owned()
                } else {
                    String::new()
                }));
            }
            // v7.39 (round 742) — no Vec, no full collection: a positive
            // n stops at the nth field, a negative one walks rsplit the
            // same way (the field SETS are identical; only the order
            // flips). The old collect built every field of every row
            // just to keep (usually) the second one.
            let field = if n > 0 {
                s.split(&delim[..]).nth((n - 1) as usize)
            } else {
                s.rsplit(&delim[..]).nth((-n - 1) as usize)
            };
            Ok(Value::text(field.unwrap_or("").to_string()))
        }
        // PG `translate(s, from, to)` — char-by-char positional
        // mapping. Each codepoint in `from` is replaced by the
        // codepoint at the same index in `to`. When `from` is
        // longer than `to`, the extra `from` codepoints are
        // DELETED (not replaced). When `from` has duplicates,
        // the FIRST occurrence's mapping wins. NULL → NULL.
        "translate" => {
            if args.len() != 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("translate"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let s = value_to_format_text(&args[0]);
            let from = value_to_format_text(&args[1]);
            let to = value_to_format_text(&args[2]);
            let from_chars: Vec<char> = from.chars().collect();
            let to_chars: Vec<char> = to.chars().collect();
            // Build the codepoint map. First occurrence wins.
            let mut map: alloc::collections::BTreeMap<char, Option<char>> =
                alloc::collections::BTreeMap::new();
            for (i, &fc) in from_chars.iter().enumerate() {
                if map.contains_key(&fc) {
                    continue;
                }
                let replacement = to_chars.get(i).copied();
                map.insert(fc, replacement);
            }
            let mut out = String::with_capacity(s.len());
            for c in s.chars() {
                match map.get(&c) {
                    Some(Some(r)) => out.push(*r),
                    Some(None) => {} // mapped to "deleted"
                    None => out.push(c),
                }
            }
            Ok(Value::text(out))
        }
        "replace" => {
            if args.len() != 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("replace"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            // v7.39 (round 608) — borrowed: `String::replace` builds the one
            // new string, and the three operands are only read.
            let s = crate::eval::strings::value_to_format_text_ref(&args[0]);
            let from = crate::eval::strings::value_to_format_text_ref(&args[1]);
            let to = crate::eval::strings::value_to_format_text_ref(&args[2]);
            if from.is_empty() {
                return Ok(Value::text(s.into_owned()));
            }
            // std `String::replace` matches PG semantics exactly:
            // non-overlapping, left-to-right, no re-scan of
            // inserted text. Sealed test surface verifies the
            // edge cases independently.
            Ok(Value::text(s.replace(from.as_ref(), to.as_ref())))
        }
        "trim" | "btrim" => string_trim(args, TrimSide::Both, "trim"),
        "ltrim" => string_trim(args, TrimSide::Left, "ltrim"),
        "rtrim" => string_trim(args, TrimSide::Right, "rtrim"),
        "concat_ws" => {
            if args.is_empty() {
                return Err(EvalError::TypeMismatch {
                    detail: "concat_ws() requires at least 1 arg (the separator)".into(),
                });
            }
            // NULL separator poisons the result.
            if matches!(&args[0], Value::Null) {
                return Ok(Value::Null);
            }
            // v7.39 (round 761, F31 tranche 2 #41) — PG has no
            // concat_ws overload for a non-text separator
            // (`concat_ws(0, 'a', 'b')` refuses with "function
            // concat_ws(integer, unknown, unknown) does not exist",
            // PG18-measured); the old arm coerced it. MySQL's
            // CONCAT_WS coerces, so that dialect keeps it.
            if !ctx.mysql_dialect && !matches!(&args[0], Value::Text(_)) {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "concat_ws() needs a text separator, got {}",
                        crate::conversions::pg_type_name_for_error_opt(args[0].data_type())
                    ),
                });
            }
            let sep = super::strings::value_to_format_text_styled_ref(&args[0], &ctx.render_style);
            // v7.39 (round 612) — see `concat`.
            let mut out = String::with_capacity(
                concat_capacity_hint(&args[1..]) + sep.len() * args.len(),
            );
            let mut first = true;
            for v in &args[1..] {
                if matches!(v, Value::Null) {
                    continue;
                }
                if first {
                    first = false;
                } else {
                    out.push_str(&sep);
                }
                out.push_str(&super::strings::value_to_format_text_styled_ref(
                    v,
                    &ctx.render_style,
                ));
            }
            Ok(Value::text(out))
        }
        // v7.17.0 Phase 3.7 — PG regex function family.
        // v7.39 (read01 varlena.c) — the pg_proc-level text operator
        // support functions callable by name.
        "texteq" | "textne" | "text_lt" | "text_le" | "text_gt" | "text_ge" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let (Value::Text(a), Value::Text(b)) = (&args[0], &args[1]) else {
                return Err(EvalError::TypeMismatch {
                    detail: format!("{name}() needs text args"),
                });
            };
            let ord = a.as_ref().cmp(b.as_ref());
            use core::cmp::Ordering as O;
            Ok(Value::Bool(match name {
                "texteq" => ord == O::Equal,
                "textne" => ord != O::Equal,
                "text_lt" => ord == O::Less,
                "text_le" => ord != O::Greater,
                "text_gt" => ord == O::Greater,
                _ => ord != O::Less,
            }))
        }
        "regexp_matches" => regexp_matches(args),
        // v7.39 (read01 regexp.c) — SIMILAR TO family.
        "__similar_to" => super::regexp::similar_to_match(args),
        "__substring_similar" => super::regexp::substring_similar(args),
        "similar_to_escape" => {
            if !matches!(args.len(), 1 | 2) {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("similar_to_escape"), types: arg_type_list(args) });
            }
            let Value::Text(pat) = &args[0] else {
                return Ok(Value::Null);
            };
            let esc = match args.get(1) {
                None => None,
                Some(Value::Null) => return Ok(Value::Null),
                Some(Value::Text(e)) => Some(e.as_ref().to_string()),
                Some(_) => return Ok(Value::Null),
            };
            super::regexp::similar_to_regex(pat.as_ref(), esc.as_deref()).map(Value::text)
        }
        "similar_escape" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("similar_escape"), types: arg_type_list(args) });
            }
            let Value::Text(pat) = &args[0] else {
                return Ok(Value::Null);
            };
            // A NULL escape selects the default backslash (PG quirk of the
            // legacy 2-arg form).
            let esc = match &args[1] {
                Value::Null => None,
                Value::Text(e) => Some(e.as_ref().to_string()),
                _ => return Ok(Value::Null),
            };
            super::regexp::similar_to_regex(pat.as_ref(), esc.as_deref()).map(Value::text)
        }
        // PG 10+ singular form: first match as text[], NULL when
        // no match.
        "regexp_match" => super::regexp::regexp_match(args),
        "regexp_replace" => regexp_replace(args),
        "regexp_split_to_array" => regexp_split_to_array(args),
        // v7.37.17 (17.6 siblings) — PG 15+ regexp family.
        "regexp_count" => super::regexp::regexp_count(args),
        "regexp_instr" => super::regexp::regexp_instr(args),
        "regexp_substr" => super::regexp::regexp_substr(args),
        "regexp_like" => super::regexp::regexp_like(args),
        // v7.17.0 Phase 3.P0-28 — PG JSON builder family.
        // to_json / to_jsonb coerce any value to JSON text (NULL
        // becomes the JSON literal 'null', not SQL NULL).
        // v7.38 (read01, T9) — row_to_json is to_json restricted to a composite;
        // it accepts an optional pretty-print flag (ignored here). A composite
        // argument renders as a JSON object via value_to_json_text.
        "to_json" | "to_jsonb" | "row_to_json" | "row_to_jsonb" => {
            let is_row = name == "row_to_json" || name == "row_to_jsonb";
            let ok_arity = if is_row {
                args.len() == 1 || args.len() == 2
            } else {
                args.len() == 1
            };
            if !ok_arity {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            // v7.39 (round 603) — PG's to_json / to_jsonb / row_to_json /
            // row_to_jsonb are STRICT: a NULL argument gives a NULL result,
            // not the JSON scalar `null`. SPG answered `null` for every one
            // of them, so `SELECT to_jsonb(NULL::int) IS NULL` came back
            // false where PG says true.
            if matches!(args[0], Value::Null) {
                return Ok(Value::Null);
            }
            // v7.39 (round 603) — a simple scalar's canonical jsonb is not
            // in doubt, so it skips the format-then-reparse round trip.
            if !is_row
                && name == "to_jsonb"
                && let Some(v) = crate::json::to_jsonb_scalar(&args[0])
            {
                return Ok(v);
            }
            // Json input passes through verbatim — PG identity.
            let out = if let Value::Json(s) = &args[0] {
                Value::json(s.clone())
            } else {
                Value::json(crate::json::value_to_json_text(&args[0]))
            };
            // v7.39 (read01 json.c) — row_to_json(record, true): PG's
            // pretty flag joins fields with ",\n " instead of ",".
            let out = if is_row
                && matches!(args.get(1), Some(Value::Bool(true)))
            {
                if let Value::Composite(fields) = &args[0] {
                    let mut pretty = String::from("{");
                    for (i, (fname, fv)) in fields.iter().enumerate() {
                        if i > 0 {
                            pretty.push_str(",\n ");
                        }
                        pretty.push_str(&crate::json::value_to_json_text(
                            &Value::text(fname.clone()),
                        ));
                        pretty.push(':');
                        pretty.push_str(&crate::json::value_to_json_text(fv));
                    }
                    pretty.push('}');
                    Value::json(pretty)
                } else {
                    out
                }
            } else {
                out
            };
            // to_jsonb yields canonical jsonb; to_json stays verbatim.
            if name == "to_jsonb" || name == "row_to_jsonb" {
                Ok(crate::json::canonicalize_value(out))
            } else {
                Ok(out)
            }
        }
        // v7.39 (read01 json.c) — SQL:2016 json_scalar / json_serialize.
        // v7.39 (read01 misc.c) — pg_basetype(regtype): the innermost
        // base type of a domain chain; a non-domain returns itself. SPG's
        // regtype carries the type NAME.
        "pg_basetype" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("pg_basetype"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.39 (round 648) — a regtype arrives as `Value::RegType`
                // now, carrying its oid alongside the name. Everything
                // below wants the name, which is the half it always had.
                Value::Text(_) | Value::RegType(..) => {
                    let s = match &args[0] {
                        Value::Text(s) => s.as_ref(),
                        Value::RegType(_, n) => n.as_ref(),
                        _ => unreachable!(),
                    };
                    let name = s.trim().to_ascii_lowercase();
                    if let Some(dom) = ctx
                        .catalog
                        .and_then(|cat| cat.domain_types().get(name.as_str()))
                    {
                        // Domains store their resolved base DataType, so a
                        // single hop reaches the innermost base.
                        if let Some(n) =
                            crate::eval::pg_typeof_name_for_datatype(dom.base_type)
                        {
                            return Ok(Value::text(n));
                        }
                    }
                    // Non-domain: canonicalize the spelling like PG's
                    // regtype output ('int4' -> 'integer').
                    if let Some(dt) = crate::conversions::type_name_to_data_type(&name) {
                        if let Some(n) = crate::eval::pg_typeof_name_for_datatype(dt) {
                            return Ok(Value::text(n));
                        }
                    }
                    Ok(Value::text(name))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "pg_basetype() needs regtype, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.39 (read01 like.c) — like_escape(pattern, esc): rewrite a
        // pattern that uses a custom escape into the default-backslash
        // convention (PG's ESCAPE-clause helper function).
        "like_escape" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("like_escape"), types: arg_type_list(args) });
            }
            let (pat, esc) = match (&args[0], &args[1]) {
                (Value::Null, _) | (_, Value::Null) => return Ok(Value::Null),
                (Value::Text(p), Value::Text(e)) => (p.as_ref(), e.as_ref()),
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "like_escape() takes text args".into(),
                    });
                }
            };
            let esc_ch = esc.chars().next();
            let mut out = String::with_capacity(pat.len() + 4);
            let mut it = pat.chars().peekable();
            while let Some(c) = it.next() {
                if Some(c) == esc_ch {
                    match it.next() {
                        // Escaped char: keep it escaped with backslash when
                        // it is a wildcard, literal otherwise.
                        Some(n) if n == '%' || n == '_' || n == '\\' => {
                            out.push('\\');
                            out.push(n);
                        }
                        Some(n) => out.push(n),
                        None => {}
                    }
                } else if c == '\\' {
                    // A literal backslash must be escaped under the new
                    // convention.
                    out.push('\\');
                    out.push('\\');
                } else {
                    out.push(c);
                }
            }
            Ok(Value::text(out))
        }
        "json_scalar" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("json_scalar"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) {
                return Ok(Value::Null);
            }
            Ok(Value::json(crate::json::value_to_json_text(&args[0])))
        }
        "json_serialize" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("json_serialize"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Json(s) => Ok(Value::text(s.clone())),
                Value::Text(s) => Ok(Value::text(s.to_string())),
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "json_serialize() needs json, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        "jsonb_build_object" => match crate::json::build_object_canonical(args) {
            Some(v) => Ok(v),
            None => crate::json::build_object(args).map(crate::json::canonicalize_value),
        },
        "json_build_object" => crate::json::build_object(args),
        // Catalog function forms of the ? / ?| / ?& / @> / <@
        // operators — same helpers the operators use.
        "jsonb_exists" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("jsonb_exists"), types: arg_type_list(args) });
            }
            crate::json::key_exists(&args[0], &args[1])
        }
        "jsonb_exists_any" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("jsonb_exists_any"), types: arg_type_list(args) });
            }
            crate::json::keys_any(&args[0], &args[1])
        }
        "jsonb_exists_all" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("jsonb_exists_all"), types: arg_type_list(args) });
            }
            crate::json::keys_all(&args[0], &args[1])
        }
        "jsonb_contains" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("jsonb_contains"), types: arg_type_list(args) });
            }
            crate::json::contains(&args[0], &args[1])
        }
        "jsonb_contained" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("jsonb_contained"), types: arg_type_list(args) });
            }
            // a <@ b  ==  b @> a.
            crate::json::contains(&args[1], &args[0])
        }
        // Catalog function forms of the -> / ->> operators —
        // json_object_field(doc, key), json_array_element(doc, i)
        // + _text variants + jsonb_ twins. Some ORMs/drivers call
        // these by name instead of emitting the operator. Delegates
        // to the operators' path_walk with a single-step path.
        "json_object_field"
        | "jsonb_object_field"
        | "json_object_field_text"
        | "jsonb_object_field_text"
        | "json_array_element"
        | "jsonb_array_element"
        | "json_array_element_text"
        | "jsonb_array_element_text" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let as_text = name.ends_with("_text");
            let step = if name.contains("array_element") {
                match &args[1] {
                    Value::Int(n) => n.to_string(),
                    Value::BigInt(n) => n.to_string(),
                    Value::SmallInt(n) => n.to_string(),
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "{name}() index must be integer, got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                }
            } else {
                match &args[1] {
                    Value::Text(s) => s.as_ref().to_string(),
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "{name}() key must be text, got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                }
            };
            let path = alloc::format!("{{{step}}}");
            crate::json::path_walk(&args[0], &Value::text(path), as_text)
        }
        // v7.37.17 (17.6 siblings) — json_extract_path(json,
        // VARIADIC path...) + _text variants. Function form of the
        // #> / #>> operators. Delegates to the same path_walk used
        // by the operators, converting the variadic tail into the
        // '{a,b}' text-array form path_walk expects.
        "json_extract_path"
        | "jsonb_extract_path"
        | "json_extract_path_text"
        | "jsonb_extract_path_text" => {
            if args.len() < 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) {
                return Ok(Value::Null);
            }
            let mut path = alloc::string::String::from("{");
            for (i, step) in args[1..].iter().enumerate() {
                if i > 0 {
                    path.push(',');
                }
                match step {
                    Value::Null => return Ok(Value::Null),
                    Value::Text(s) => path.push_str(s),
                    Value::Int(n) => path.push_str(&alloc::format!("{n}")),
                    Value::BigInt(n) => path.push_str(&alloc::format!("{n}")),
                    Value::SmallInt(n) => path.push_str(&alloc::format!("{n}")),
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "{name}(): path elements must be text, got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                }
            }
            path.push('}');
            let as_text = name.ends_with("_text");
            crate::json::path_walk(&args[0], &Value::text(path), as_text)
        }
        // v7.37.17 (17.6 siblings) — json_object(text[]) /
        // jsonb_object(text[]) build an object from a flat array
        // of alternating key/value pairs. 2-array form
        // json_object(keys, values) also supported.
        "json_object" | "jsonb_object" => {
            // v7.39 (round 391) — MySQL `JSON_OBJECT(k1, v1, k2, v2, …)` is
            // the variadic key/value constructor (PG's json_build_object),
            // not PG's array-based `json_object(text[] [, text[]])`. A NULL
            // value is kept (`JSON_OBJECT('a', NULL)` is `{"a": null}`).
            // Canonicalise so the render matches MariaDB's `{"k": 1}` (space
            // after the colon), like `jsonb_build_object`.
            if ctx.mysql_dialect && name == "json_object" {
                return crate::json::build_object(args).map(crate::json::canonicalize_value);
            }
            if args.is_empty() || args.len() > 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            // v7.38 (read01 sweep) — PG coerces an untyped `'{a,b}'` literal to
            // text[] for the json_object(text[] [, text[]]) signature. SPG keeps
            // it as text, so accept a Text arg that parses as an array literal
            // (the ARRAY[...] and ::text[] spellings already arrive as TextArray).
            let args: alloc::vec::Vec<Value> = args
                .iter()
                .map(|a| match a {
                    Value::Text(s) => match crate::conversions::decode_text_array_literal(s) {
                        Ok(arr) => Value::TextArray(arr),
                        Err(_) => a.clone(),
                    },
                    other => other.clone(),
                })
                .collect();
            fn escape_into(s: &str, out: &mut alloc::string::String) {
                out.push('"');
                for c in s.chars() {
                    match c {
                        '"' => out.push_str("\\\""),
                        '\\' => out.push_str("\\\\"),
                        '\n' => out.push_str("\\n"),
                        '\r' => out.push_str("\\r"),
                        '\t' => out.push_str("\\t"),
                        c if (c as u32) < 0x20 => {
                            out.push_str(&alloc::format!("\\u{:04x}", c as u32));
                        }
                        c => out.push(c),
                    }
                }
                out.push('"');
            }
            let mut out = alloc::string::String::from("{");
            if args.len() == 1 {
                // Flat array: [k1, v1, k2, v2, ...]
                let items = match &args[0] {
                    Value::TextArray(items) => items,
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "json_object(): needs text[], got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                };
                if items.len() % 2 != 0 {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "json_object(): array must have even length, got {}",
                            items.len()
                        ),
                    });
                }
                let mut first = true;
                let (pairs, _) = items.as_chunks::<2>();
                for pair in pairs {
                    let Some(key) = &pair[0] else {
                        return Err(EvalError::TypeMismatch {
                            detail: "json_object(): key cannot be NULL".into(),
                        });
                    };
                    if !first {
                        out.push_str(", ");
                    }
                    first = false;
                    escape_into(key, &mut out);
                    out.push_str(" : ");
                    match &pair[1] {
                        Some(v) => escape_into(v, &mut out),
                        None => out.push_str("null"),
                    }
                }
            } else {
                // 2-array form: keys[], values[].
                let (keys, values) = match (&args[0], &args[1]) {
                    (Value::TextArray(k), Value::TextArray(v)) => (k, v),
                    (a, b) => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "json_object(): needs (text[], text[]), got ({:?}, {:?})",
                                a.data_type(),
                                b.data_type()
                            ),
                        });
                    }
                };
                if keys.len() != values.len() {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "json_object(): key/value arrays differ in length ({} vs {})",
                            keys.len(),
                            values.len()
                        ),
                    });
                }
                let mut first = true;
                for (k, v) in keys.iter().zip(values.iter()) {
                    let Some(key) = k else {
                        return Err(EvalError::TypeMismatch {
                            detail: "json_object(): key cannot be NULL".into(),
                        });
                    };
                    if !first {
                        out.push_str(", ");
                    }
                    first = false;
                    escape_into(key, &mut out);
                    out.push_str(" : ");
                    match v {
                        Some(val) => escape_into(val, &mut out),
                        None => out.push_str("null"),
                    }
                }
            }
            out.push('}');
            // v7.38 (read01, T-json-ws) — json_object emits ` : ` (built
            // above); jsonb_object canonicalises to the `: ` jsonb form.
            if name == "jsonb_object" {
                return Ok(crate::json::canonicalize_value(Value::json(out)));
            }
            Ok(Value::json(out))
        }
        // "json_array" is MySQL's spelling of json_build_array.
        "jsonb_build_array" => {
            crate::json::build_array(args).map(crate::json::canonicalize_value)
        }
        "json_build_array" | "json_array" => crate::json::build_array(args),
        // v7.37.17 (17.6 siblings) — MySQL path-based JSON functions
        // (json.rs mysql_path_steps parser: $, .key, ."quoted", [N];
        // wildcards error honestly).
        "json_extract" => crate::json::mysql_json_extract(args),
        "json_contains_path" => crate::json::mysql_json_contains_path(args),
        "json_array_append" => crate::json::mysql_json_array_append(args),
        "json_array_insert" => crate::json::mysql_json_array_insert(args),
        "json_contains" => crate::json::mysql_json_contains(args),
        "json_merge_patch" => crate::json::mysql_json_merge_patch(args),
        // "json_merge" is the deprecated MySQL alias for _preserve.
        "json_merge_preserve" | "json_merge" => {
            crate::json::mysql_json_merge_preserve(args)
        }
        "json_overlaps" => crate::json::mysql_json_overlaps(args),
        "json_search" => crate::json::mysql_json_search(args),
        "json_value" => crate::json::mysql_json_value(args),
        // v7.37.17 (17.6 siblings) — MySQL non-path JSON functions.
        // v7.37.17 (17.6 siblings) — the SQL:2016 / PG 16
        // `IS [NOT] JSON [kind]` predicate lowers onto this. Never
        // errors: invalid JSON is simply false.
        "pg_is_json" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("pg_is_json"), types: arg_type_list(args) });
            }
            let Value::Text(kind) = &args[1] else {
                return Err(EvalError::TypeMismatch {
                    detail: "pg_is_json() kind must be text".into(),
                });
            };
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Json(s) | Value::Text(s) => {
                    let Ok(parsed) = crate::json::parse(s) else {
                        return Ok(Value::Bool(false));
                    };
                    let ok = match kind.as_ref() {
                        "object" => matches!(parsed, crate::json::JsonValue::Object(_)),
                        "array" => matches!(parsed, crate::json::JsonValue::Array(_)),
                        "scalar" => !matches!(
                            parsed,
                            crate::json::JsonValue::Object(_)
                                | crate::json::JsonValue::Array(_)
                        ),
                        _ => true, // "value" — any valid JSON
                    };
                    Ok(Value::Bool(ok))
                }
                // Non-text values are not JSON text.
                _ => Ok(Value::Bool(false)),
            }
        }
        "json_valid" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("json_valid"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Json(s) | Value::Text(s) => {
                    Ok(Value::Bool(crate::json::parse(s).is_ok()))
                }
                _ => Ok(Value::Bool(false)),
            }
        }
        // MySQL JSON_TYPE: uppercase names with the INTEGER/DOUBLE
        // distinction (unlike PG's lowercase jsonb_typeof).
        "json_type" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("json_type"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Json(s) | Value::Text(s) => {
                    let parsed = crate::json::parse(s).map_err(|e| {
                        EvalError::TypeMismatch {
                            detail: format!("json_type(): invalid JSON: {e}"),
                        }
                    })?;
                    let name = match &parsed {
                        crate::json::JsonValue::Object(_) => "OBJECT",
                        crate::json::JsonValue::Array(_) => "ARRAY",
                        crate::json::JsonValue::String(_) => "STRING",
                        crate::json::JsonValue::Bool(_) => "BOOLEAN",
                        crate::json::JsonValue::Null => "NULL",
                        crate::json::JsonValue::Number(x) => {
                            if *x == libm::trunc(*x) {
                                "INTEGER"
                            } else {
                                "DOUBLE"
                            }
                        }
                        crate::json::JsonValue::NumberText(t) => {
                            if t.contains('.') || t.contains('e') || t.contains('E') {
                                "DOUBLE"
                            } else {
                                "INTEGER"
                            }
                        }
                    };
                    Ok(Value::text(alloc::string::String::from(name)))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "json_type() needs json, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // MySQL JSON_LENGTH: object → member count, array → element
        // count, scalar → 1.
        "json_length" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("json_length"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Json(s) | Value::Text(s) => {
                    let parsed = crate::json::parse(s).map_err(|e| {
                        EvalError::TypeMismatch {
                            detail: format!("json_length(): invalid JSON: {e}"),
                        }
                    })?;
                    let n = match &parsed {
                        crate::json::JsonValue::Object(members) => members.len(),
                        crate::json::JsonValue::Array(items) => items.len(),
                        _ => 1,
                    };
                    Ok(Value::Int(n as i32))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "json_length() needs json, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // MySQL JSON_KEYS: the object's top-level keys as a JSON
        // array (["a","b"]), not a SQL array.
        "json_keys" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("json_keys"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Json(s) | Value::Text(s) => {
                    let parsed = crate::json::parse(s).map_err(|e| {
                        EvalError::TypeMismatch {
                            detail: format!("json_keys(): invalid JSON: {e}"),
                        }
                    })?;
                    match parsed {
                        crate::json::JsonValue::Object(members) => {
                            let mut out = alloc::string::String::from("[");
                            for (i, (k, _)) in members.iter().enumerate() {
                                if i > 0 {
                                    out.push_str(", ");
                                }
                                out.push('"');
                                for c in k.chars() {
                                    match c {
                                        '"' => out.push_str("\\\""),
                                        '\\' => out.push_str("\\\\"),
                                        c => out.push(c),
                                    }
                                }
                                out.push('"');
                            }
                            out.push(']');
                            Ok(Value::Json(alloc::borrow::Cow::Owned(out)))
                        }
                        // Non-object → NULL (MySQL semantics).
                        _ => Ok(Value::Null),
                    }
                }
                other => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "json_keys() needs json, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // MySQL JSON_DEPTH: scalar / empty object / empty array = 1;
        // each level of nesting adds 1.
        "json_depth" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("json_depth"), types: arg_type_list(args) });
            }
            fn depth(v: &crate::json::JsonValue) -> i32 {
                match v {
                    crate::json::JsonValue::Object(members) => {
                        1 + members.iter().map(|(_, x)| depth(x)).max().unwrap_or(0)
                    }
                    crate::json::JsonValue::Array(items) => {
                        1 + items.iter().map(depth).max().unwrap_or(0)
                    }
                    _ => 1,
                }
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Json(s) | Value::Text(s) => {
                    let parsed = crate::json::parse(s).map_err(|e| {
                        EvalError::TypeMismatch {
                            detail: format!("json_depth(): invalid JSON: {e}"),
                        }
                    })?;
                    Ok(Value::Int(depth(&parsed)))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "json_depth() needs json, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // MySQL JSON_QUOTE: wrap a string as a JSON string literal.
        "json_quote" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("json_quote"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Text(s) => {
                    let mut out = alloc::string::String::from("\"");
                    for c in s.chars() {
                        match c {
                            '"' => out.push_str("\\\""),
                            '\\' => out.push_str("\\\\"),
                            '\n' => out.push_str("\\n"),
                            '\r' => out.push_str("\\r"),
                            '\t' => out.push_str("\\t"),
                            c if (c as u32) < 0x20 => {
                                out.push_str(&alloc::format!("\\u{:04x}", c as u32));
                            }
                            c => out.push(c),
                        }
                    }
                    out.push('"');
                    Ok(Value::Json(alloc::borrow::Cow::Owned(out)))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "json_quote() needs text, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // MySQL JSON_UNQUOTE: a JSON string loses its quotes; other
        // JSON values render as their compact text.
        "json_unquote" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("json_unquote"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Json(s) | Value::Text(s) => {
                    let trimmed = s.trim();
                    if trimmed.starts_with('"') {
                        let parsed = crate::json::parse(trimmed).map_err(|e| {
                            EvalError::TypeMismatch {
                                detail: format!("json_unquote(): invalid JSON: {e}"),
                            }
                        })?;
                        match parsed {
                            crate::json::JsonValue::String(inner) => Ok(Value::text(inner)),
                            _ => Ok(Value::text(trimmed.to_string())),
                        }
                    } else {
                        Ok(Value::text(trimmed.to_string()))
                    }
                }
                other => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "json_unquote() needs json, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // MySQL JSON_STORAGE_SIZE: bytes used to store the value —
        // SPG stores JSON as text, so this is the compact text's
        // byte length (real for SPG's storage model).
        "json_storage_size" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("json_storage_size"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Json(s) | Value::Text(s) => Ok(Value::Int(s.len() as i32)),
                other => Err(EvalError::TypeMismatch {
                    detail: format!(
                        "json_storage_size() needs json, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // json_set serves two dialects: MySQL's '$.x' string paths
        // route to the MySQL mutator; PG's text-array path spelling
        // ('{a,b}') stays on crate::json::set.
        "jsonb_set" | "json_set"
            if args.len() >= 3
                && matches!(&args[1], Value::Text(p) if p.trim_start().starts_with('$')) =>
        {
            crate::json::mysql_json_set(args)
        }
        "jsonb_set" => crate::json::set(args).map(crate::json::canonicalize_value),
        "json_set" => crate::json::set(args),
        // v7.37.17 (17.6 siblings) — MySQL JSON mutation family on
        // the '$.x' path machinery.
        "json_replace" => crate::json::mysql_json_replace(args),
        "json_remove" => crate::json::mysql_json_remove(args),
        // jsonb_set_lax — jsonb_set with configurable SQL-NULL
        // new_value handling (PG 13+). Treatments:
        //   use_json_null (default) / raise_exception /
        //   return_target / delete_key
        "jsonb_set_lax" => {
            if !(3..=5).contains(&args.len()) {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("jsonb_set_lax"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) || matches!(args[1], Value::Null)
            {
                return Ok(Value::Null);
            }
            if !matches!(args[2], Value::Null) {
                // Non-NULL new_value — plain jsonb_set.
                return crate::json::set(&args[..args.len().min(4)])
                    .map(crate::json::canonicalize_value);
            }
            let treatment = match args.get(4) {
                None | Some(Value::Null) => "use_json_null",
                Some(Value::Text(s)) => s.as_ref(),
                Some(other) => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "jsonb_set_lax() treatment must be text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            // Every jsonb_set_lax result is jsonb, so canonicalise it to PG's
            // spaced form (`{"a": 1, "b": null}`), like jsonb_set does.
            match treatment {
                "use_json_null" => {
                    let mut adjusted: alloc::vec::Vec<Value<'_>> =
                        args[..2].to_vec();
                    adjusted.push(Value::json("null"));
                    if let Some(create) = args.get(3) {
                        adjusted.push(create.clone());
                    }
                    crate::json::set(&adjusted)
                }
                "raise_exception" => {
                    return Err(EvalError::TypeMismatch {
                        detail: "jsonb_set_lax(): JSON value must not be null".into(),
                    });
                }
                "return_target" => Ok(match &args[0] {
                    Value::Text(s) => Value::json(s.as_ref()),
                    other => other.clone().into_owned(),
                }),
                "delete_key" => crate::json::delete_path(&args[..2]),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "jsonb_set_lax(): invalid null_value_treatment {other:?}"
                        ),
                    });
                }
            }
            .map(crate::json::canonicalize_value)
        }
        // json_to_tsvector / jsonb_to_tsvector — reduce a JSON doc
        // to a tsvector using a filter: '"all"' or an array of
        // "string" / "numeric" / "boolean" / "key". Optional
        // leading config arg (3-arg form) is accepted and ignored
        // (SPG's FTS pipeline is single-config).
        "json_to_tsvector" | "jsonb_to_tsvector" => {
            let (doc_arg, filter_arg) = match args.len() {
                2 => (&args[0], &args[1]),
                3 => (&args[1], &args[2]),
                n => {
                    return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
                }
            };
            let doc_text = match doc_arg {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.as_ref(),
                Value::Json(s) => s.as_ref(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "{name}() needs json, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let filter_text = match filter_arg {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.as_ref(),
                Value::Json(s) => s.as_ref(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "{name}() filter must be json, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            // Parse the filter into flags.
            let filter = crate::json::parse(filter_text).map_err(|e| {
                EvalError::TypeMismatch {
                    detail: alloc::format!("{name}(): invalid filter — {e}"),
                }
            })?;
            let mut want_string = false;
            let mut want_numeric = false;
            let mut want_boolean = false;
            let mut want_key = false;
            let mut apply = |flag: &str| -> Result<(), EvalError> {
                match flag {
                    "all" => {
                        want_string = true;
                        want_numeric = true;
                        want_boolean = true;
                        want_key = true;
                    }
                    "string" => want_string = true,
                    "numeric" => want_numeric = true,
                    "boolean" => want_boolean = true,
                    "key" => want_key = true,
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "{name}(): unknown filter flag {other:?}"
                            ),
                        });
                    }
                }
                Ok(())
            };
            match &filter {
                crate::json::JsonValue::String(s) => apply(s)?,
                crate::json::JsonValue::Array(items) => {
                    for item in items {
                        match item {
                            crate::json::JsonValue::String(s) => apply(s)?,
                            _ => {
                                return Err(EvalError::TypeMismatch {
                                    detail: alloc::format!(
                                        "{name}(): filter array must hold strings"
                                    ),
                                });
                            }
                        }
                    }
                }
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "{name}(): filter must be a string or string array"
                        ),
                    });
                }
            }
            let doc = crate::json::parse(doc_text).map_err(|e| {
                EvalError::TypeMismatch {
                    detail: alloc::format!("{name}(): invalid JSON — {e}"),
                }
            })?;
            // v7.39 (read01 round 43) — collect the selected scalars as
            // raw segments in document order, then run the whole stream
            // through the config's to_tsvector pipeline so the result is a
            // real stemmed, positioned tsvector (not bare joined text).
            fn collect(
                node: &crate::json::JsonValue,
                want: (bool, bool, bool, bool),
                out: &mut alloc::vec::Vec<alloc::string::String>,
            ) {
                let (s, n, b, k) = want;
                match node {
                    crate::json::JsonValue::String(v) if s => out.push(v.clone()),
                    crate::json::JsonValue::Number(v) if n => {
                        out.push(alloc::format!("{v}"));
                    }
                    crate::json::JsonValue::NumberText(v) if n => {
                        out.push(v.clone());
                    }
                    crate::json::JsonValue::Bool(v) if b => {
                        out.push(alloc::format!("{v}"));
                    }
                    crate::json::JsonValue::Array(items) => {
                        for item in items {
                            collect(item, want, out);
                        }
                    }
                    crate::json::JsonValue::Object(entries) => {
                        for (key, val) in entries {
                            if k {
                                out.push(key.clone());
                            }
                            collect(val, want, out);
                        }
                    }
                    _ => {}
                }
            }
            let mut segments = alloc::vec::Vec::new();
            collect(
                &doc,
                (want_string, want_numeric, want_boolean, want_key),
                &mut segments,
            );
            // Resolve the text-search config (arg 0 in the 3-arg form,
            // else the session default; unknown → error like the tsquery
            // builders).
            let config = if args.len() == 3 {
                match &args[0] {
                    Value::Null => return Ok(Value::Null),
                    Value::Text(c) => {
                        crate::fts::TsConfig::from_name(c).ok_or_else(|| EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "text search config not implemented: {c:?} (supported: simple, english)"
                            ),
                        })?
                    }
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "{name}() config arg must be text, got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                }
            } else {
                // v7.39 (read01 round 44) — unset default resolves to
                // english, matching PG's initdb default.
                match ctx.default_text_search_config {
                    Some(n) => crate::fts::TsConfig::from_name(n)
                        .unwrap_or(crate::fts::TsConfig::English),
                    None => crate::fts::TsConfig::English,
                }
            };
            // PG runs each selected scalar through to_tsvector separately
            // and concatenates with a one-position gap between values, so a
            // phrase can't span two JSON scalars. Replicate that: accumulate
            // a base offset advanced by each segment's max position + 1.
            let mut merged: alloc::vec::Vec<spg_storage::TsLexeme> =
                alloc::vec::Vec::new();
            let mut base: u16 = 0;
            for seg in &segments {
                let lexs = crate::fts::to_tsvector(config, seg);
                let mut seg_max: u16 = 0;
                for lex in &lexs {
                    for p in &lex.positions {
                        if *p > seg_max {
                            seg_max = *p;
                        }
                        let g = base.saturating_add(*p);
                        match merged
                            .binary_search_by(|l| l.word.as_str().cmp(lex.word.as_str()))
                        {
                            Ok(idx) => {
                                if !merged[idx].positions.contains(&g) {
                                    merged[idx].positions.push(g);
                                }
                            }
                            Err(idx) => {
                                merged.insert(
                                    idx,
                                    spg_storage::TsLexeme {
                                        word: lex.word.clone(),
                                        positions: alloc::vec![g],
                                        weight: 0,
                                    },
                                );
                            }
                        }
                    }
                }
                base = base.saturating_add(seg_max).saturating_add(1);
            }
            Ok(Value::TsVector(merged))
        }
        // pg_collation_for(any) — the collation of the argument's
        // type. Text is collatable → PG's '"default"'; everything
        // else errors like PG ("collations are not supported").
        "pg_collation_for" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("pg_collation_for"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Text(_) => {
                    Ok(Value::text::<String>("\"default\"".into()))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "collations are not supported by type {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — jsonb_delete_path: function
        // form of the #- operator.
        "jsonb_delete_path" => {
            crate::json::delete_path(args).map(crate::json::canonicalize_value)
        }
        "json_delete_path" => crate::json::delete_path(args),
        // Same two-dialect routing as json_set above.
        "jsonb_insert" | "json_insert"
            if args.len() >= 3
                && matches!(&args[1], Value::Text(p) if p.trim_start().starts_with('$')) =>
        {
            crate::json::mysql_json_insert(args)
        }
        "jsonb_insert" => crate::json::insert(args).map(crate::json::canonicalize_value),
        "json_insert" => crate::json::insert(args),
        // v7.17.0 Phase 3.9 — PG `jsonb_path_query` family.
        // v7.37.17 (17.6 siblings) — jsonb_concat / jsonb_delete —
        // function forms of || and - operators.
        "jsonb_concat" | "json_concat" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            crate::json::concat(&args[0], &args[1])
        }
        "jsonb_delete" | "json_delete" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            crate::json::delete_key(&args[0], &args[1])
        }
        // v7.37.17 (17.6 siblings) — jsonb_path_exists(doc, path)
        // returns whether the JSONPath matches at least one item.
        // jsonb_path_match(doc, path) evaluates a boolean-predicate
        // path (we approximate with exists — full predicate
        // evaluation queues with the jsonpath engine widening).
        "jsonb_path_exists" | "json_path_exists" => {
            if args.len() < 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            if args[..2].iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let vars = match args.get(2) {
                Some(v) => crate::json::parse_path_vars(v)?,
                None => None,
            };
            let q = crate::json::path_query_vars(&args[0], &args[1], vars.as_ref())?;
            match q {
                Value::TextArray(items) => Ok(Value::Bool(!items.is_empty())),
                Value::Null => Ok(Value::Null),
                _ => Ok(Value::Bool(true)),
            }
        }
        "jsonb_path_match" | "json_path_match" => {
            if args.len() < 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            if args[..2].iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let vars = match args.get(2) {
                Some(v) => crate::json::parse_path_vars(v)?,
                None => None,
            };
            // v7.38 (read01, T8) — a top-level predicate (`$.a > 3`) evaluates
            // to a real boolean; other paths fall back to any-match.
            let pred = match crate::json::path_predicate_vars(&args[0], &args[1], vars.as_ref())
            {
                Err(_) => return Ok(Value::Null),
                Ok(v) => v,
            };
            if let Some(b) = pred {
                return Ok(Value::Bool(b));
            }
            // v7.39 (round 235) — jsonb_path_match SUPPRESSES a
            // strict-mode refusal and answers NULL (PG18.4 probe), unlike
            // jsonb_path_exists / _query, which raise it.
            match crate::json::path_query_vars(&args[0], &args[1], vars.as_ref()) {
                Err(_) => Ok(Value::Null),
                Ok(Value::TextArray(items)) => {
                    // If the first match is a boolean literal, use it;
                    // otherwise treat any-match as true.
                    match items.first() {
                        Some(Some(s)) if s == "true" => Ok(Value::Bool(true)),
                        Some(Some(s)) if s == "false" => Ok(Value::Bool(false)),
                        Some(_) => Ok(Value::Bool(true)),
                        None => Ok(Value::Bool(false)),
                    }
                }
                Ok(Value::Null) => Ok(Value::Null),
                Ok(_) => Ok(Value::Bool(true)),
            }
        }
        // v7.39 (jsonpath depth) — the jsonb_path_* family takes
        // (doc, path[, vars[, silent]]). vars is a jsonb object whose
        // keys resolve `$name` references; silent only suppresses
        // structural errors (our lax evaluator already does).
        "jsonb_path_query" | "json_path_query" => {
            if args.len() < 2 || args.len() > 4 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let vars = match args.get(2) {
                Some(v) => crate::json::parse_path_vars(v)?,
                None => None,
            };
            crate::json::path_query_vars(&args[0], &args[1], vars.as_ref())
        }
        "jsonb_path_query_first" | "json_path_query_first" => {
            if args.len() < 2 || args.len() > 4 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let vars = match args.get(2) {
                Some(v) => crate::json::parse_path_vars(v)?,
                None => None,
            };
            crate::json::path_query_first_vars(&args[0], &args[1], vars.as_ref())
        }
        "jsonb_path_query_array" | "json_path_query_array" => {
            if args.len() < 2 || args.len() > 4 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let vars = match args.get(2) {
                Some(v) => crate::json::parse_path_vars(v)?,
                None => None,
            };
            crate::json::path_query_array_vars(&args[0], &args[1], vars.as_ref())
        }
        // v7.17.0 Phase 7 — INET / CIDR network helpers.
        "host" => inet_host(args),
        "network" => inet_network(args),
        "masklen" => inet_masklen(args),
        "set_masklen" => super::inet::inet_set_masklen(args),
        "abbrev" => super::inet::inet_abbrev(args),
        // v7.37.17 (17.6 siblings) — completing the INET family.
        "family" => super::inet::inet_family(args),
        "netmask" => super::inet::inet_netmask(args),
        "hostmask" => super::inet::inet_hostmask(args),
        "broadcast" => super::inet::inet_broadcast(args),
        "inet_same_family" => super::inet::inet_same_family(args),
        // inet_merge(a, b) — the smallest network including both.
        "inet_merge" => super::inet::inet_merge(args),
        // v7.37.17 (17.6 siblings) — MySQL network address helpers.
        "inet_aton" => super::inet::mysql_inet_aton(args),
        "inet_ntoa" => super::inet::mysql_inet_ntoa(args),
        "inet6_aton" => super::inet::mysql_inet6_aton(args),
        "inet6_ntoa" => super::inet::mysql_inet6_ntoa(args),
        "is_ipv4" => super::inet::mysql_is_ipv4(args),
        "is_ipv6" => super::inet::mysql_is_ipv6(args),
        // macaddr8_set7bit — EUI-64 → modified EUI-64.
        "macaddr8_set7bit" => super::inet::macaddr8_set7bit(args),
        // Connection-address probes. PG returns NULL for these on
        // Unix-socket connections; SPG embedded has no TCP
        // connection at all, so NULL is the honest PG-shaped
        // answer (monitoring dashboards render it as "local").
        "inet_client_addr" | "inet_server_addr" | "inet_client_port"
        | "inet_server_port" => Ok(Value::Null),
        // timeofday() — PG legacy wall-clock as formatted text
        // ('Dow Mon DD HH24:MI:SS.US YYYY TZ'). Uses the same
        // deterministic 2020-01-01 UTC anchor as the rest of the
        // wall-clock stubs until v7.38 wall-clock plumbing.
        "timeofday" => {
            if !args.is_empty() {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("timeofday"), types: arg_type_list(args) });
            }
            // 2020-01-01 00:00:00 UTC was a Wednesday.
            Ok(Value::text::<String>(
                "Wed Jan 01 00:00:00.000000 2020 UTC".into(),
            ))
        }
        // v6.4.3 — encode/decode + error_on_null SQL function bundle.
        "encode" => encode_text(args),
        "decode" => decode_text(args),
        // pgcrypto ASCII armor — real RFC 4880 §6 implementation
        // (base64 body + CRC-24 trailer).
        "armor" => super::encoding::pgp_armor(args),
        "dearmor" => super::encoding::pgp_dearmor(args),
        // PGP encryption surface — needs AES/blowfish ciphers not
        // in the dep graph; errors honestly (queued with the
        // pgcrypto epic) instead of producing fake ciphertext.
        "pgp_sym_encrypt" | "pgp_sym_decrypt" | "pgp_sym_encrypt_bytea"
        | "pgp_sym_decrypt_bytea" | "pgp_pub_encrypt" | "pgp_pub_decrypt"
        | "pgp_pub_encrypt_bytea" | "pgp_pub_decrypt_bytea" => {
            Err(EvalError::TypeMismatch {
                detail: alloc::format!(
                    "{name}(): PGP encryption not yet supported — \
                     AES/blowfish ciphers queue with the pgcrypto epic"
                ),
            })
        }
        // pgp_key_id(bytea) — key-ID extraction from a PGP packet.
        "pgp_key_id" => Ok(Value::Null),
        // v7.37.17 (17.6 siblings) — convert_from / convert_to
        // handle text ↔ bytea encoding conversion. SPG stores text as
        // UTF-8; UTF8 / SQL_ASCII therefore just reinterpret the bytes,
        // while LATIN1 (ISO-8859-1) really transcodes — every byte maps
        // 1:1 to U+0000..=U+00FF, so the conversion is exact.
        //
        //   convert_from(bytea, 'UTF8')   → text
        //   convert_to(text, 'UTF8')      → bytea
        //   convert_from(bytea, 'LATIN1') → text (byte b → codepoint b)
        //   convert_to(text, 'LATIN1')    → bytea (codepoint ≤ 0xFF)
        //
        // Any other encoding name errors; the wider transcoding matrix
        // queues with the collation/encoding epic.
        "convert_from" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("convert_from"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let b = match &args[0] {
                Value::Bytes(b) => b,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "convert_from(): needs bytea, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let enc = match &args[1] {
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "convert_from(): encoding must be text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let enc_up = enc.to_ascii_uppercase();
            // v7.38 (read01, T30) — single-byte encodings (LATIN1/2/9, KOI8-R/U)
            // transcode via a PG-sourced table; WIN125x keep their own arm;
            // UTF8/SQL_ASCII pass through.
            let table = super::encodings::encoding_table(&enc_up)
                .or_else(|| super::encodings::encoding_table(&enc_up.replace('-', "")));
            if !matches!(enc_up.as_str(), "UTF8" | "UTF-8" | "SQL_ASCII")
                && !is_win1252(&enc_up)
                && table.is_none()
            {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "convert_from(): unsupported encoding {enc:?} — SPG stores UTF-8 only; \
                         use UTF8 / SQL_ASCII / LATIN1 / LATIN2 / LATIN9 / KOI8R / KOI8U / WIN1250-1254"
                    ),
                });
            }
            let s = if let Some(t) = table {
                super::encodings::single_byte_to_utf8(b, t, &enc_up)?
            } else if is_win1252(&enc_up) {
                // Windows-1252: identity except the remapped 0x80–0x9F range.
                let mut out = alloc::string::String::with_capacity(b.len());
                for &byte in b.iter() {
                    match win1252_byte_to_char(byte) {
                        Some(c) => out.push(c),
                        None => {
                            return Err(EvalError::TypeMismatch {
                                detail: alloc::format!(
                                    "convert_from(): byte {byte:#04x} is not defined in encoding WIN1252"
                                ),
                            });
                        }
                    }
                }
                out
            } else {
                // UTF8 / SQL_ASCII: the bytes are already UTF-8.
                match core::str::from_utf8(b) {
                    Ok(v) => alloc::string::String::from(v),
                    Err(e) => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "convert_from(): input is not valid UTF-8: {e}"
                            ),
                        });
                    }
                }
            };
            Ok(Value::text(s))
        }
        "convert_to" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("convert_to"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let s = match &args[0] {
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "convert_to(): needs text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let enc = match &args[1] {
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "convert_to(): encoding must be text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let enc_up = enc.to_ascii_uppercase();
            let table = super::encodings::encoding_table(&enc_up)
                .or_else(|| super::encodings::encoding_table(&enc_up.replace('-', "")));
            if !matches!(enc_up.as_str(), "UTF8" | "UTF-8" | "SQL_ASCII")
                && !is_win1252(&enc_up)
                && table.is_none()
            {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "convert_to(): unsupported encoding {enc:?} — SPG stores UTF-8 only; \
                         use UTF8 / SQL_ASCII / LATIN1 / LATIN2 / LATIN9 / KOI8R / KOI8U / WIN1250-1254"
                    ),
                });
            }
            let bytes = if let Some(t) = table {
                super::encodings::utf8_to_single_byte(&s, t, &enc_up)?
            } else if is_win1252(&enc_up) {
                // UTF-8 text → Windows-1252 bytes.
                let mut out = alloc::vec::Vec::with_capacity(s.len());
                for ch in s.chars() {
                    match win1252_char_to_byte(ch) {
                        Some(byte) => out.push(byte),
                        None => {
                            return Err(EvalError::TypeMismatch {
                                detail: alloc::format!(
                                    "convert_to(): character {ch:?} has no equivalent in encoding WIN1252"
                                ),
                            });
                        }
                    }
                }
                out
            } else {
                s.into_bytes()
            };
            Ok(Value::Bytes(bytes.into()))
        }
        // v7.39 (read01 round 42, mbutils.c) — convert(bytea, src, dst)
        // → bytea transcodes between server encodings by decoding the
        // source bytes to SPG's UTF-8 text and re-encoding to the target,
        // composing the same tables that back convert_from / convert_to.
        // UTF8→UTF8 is the identity PG returns for a same-encoding call.
        // First arg is bytea in PG; an unknown text literal reaches us as
        // Text whose UTF-8 bytes are the same bytea, so accept both.
        "convert" => {
            if args.len() != 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("convert"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let src_bytes: alloc::borrow::Cow<'_, [u8]> = match &args[0] {
                Value::Bytes(b) => alloc::borrow::Cow::Borrowed(b.as_ref()),
                Value::Text(s) => alloc::borrow::Cow::Borrowed(s.as_bytes()),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "convert(): needs bytea, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let src = match &args[1] {
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "convert(): source encoding must be text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let dst = match &args[2] {
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "convert(): destination encoding must be text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let utf8 = decode_bytes_to_utf8(&src_bytes, &src)?;
            let out = encode_utf8_to_bytes(&utf8, &dst)?;
            Ok(Value::Bytes(out.into()))
        }
        "error_on_null" => error_on_null(args),
        // v7.12.1 — PG full-text search lexer / tsquery builders.
        // mailrs G-CRIT-3 acceptance path: `to_tsvector('english',
        // … || ' ' || … || …)` runs end-to-end against a tsvector
        // column with Porter stemming + standard english stopwords.
        "to_tsvector" => fts_to_tsvector(args, ctx),
        // v7.24 (round-16 C) — setweight(tsvector, 'A'..'D'): label
        // every lexeme. mailrs's migrate-016 search trigger builds
        // its vector as setweight(to_tsvector(…),'A') || ….
        "setweight" => fts_setweight(args),
        // v7.37.17 (17.6 siblings) — ts_headline([config,] doc,
        // query [, options]): wrap matched words in StartSel/StopSel.
        "ts_headline" => fts_ts_headline(args, ctx),
        // v7.37.17 (17.6 siblings) — ts_rewrite(query, target,
        // substitute): synonym-expansion subtree rewrite.
        "ts_rewrite" => fts_ts_rewrite(args, ctx),
        // v7.37.17 (17.6 siblings) — the boolean catalog forms of
        // the && / || / !! tsquery operators.
        "tsquery_and" => fts_tsquery_bool(args, ctx, "and"),
        "tsquery_or" => fts_tsquery_bool(args, ctx, "or"),
        "tsquery_not" => fts_tsquery_bool(args, ctx, "not"),
        // v7.24 (round-15) — string_to_array(text, delim): inverse
        // of array_to_string. PG semantics: NULL text → NULL,
        // '' → empty array, NULL delim → one element per char.
        "string_to_array" => fn_string_to_array(args),
        // v7.37.17 (17.6 siblings) — PG's built-in
        // `array_to_string(arr, delimiter [, null_string])` joins
        // array elements with delimiter; NULL elements are dropped
        // unless null_string is given (then they're replaced).
        "array_to_string" => {
            if args.len() < 2 || args.len() > 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("array_to_string"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) {
                return Ok(Value::Null);
            }
            let delim = match &args[1] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "array_to_string(): delimiter must be text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let null_replacement = match args.get(2) {
                None | Some(Value::Null) => None,
                Some(Value::Text(s)) => Some(s.to_string()),
                Some(other) => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "array_to_string(): null_string must be text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            // v7.39 (read01 round 72) — GENERIC. This was written variant by
            // variant too, so a NumericArray (or any newer element type) fell
            // into "first arg must be array" — the same arm-gap round 71 found
            // in array_remove, in the function next door.
            // v7.39 (round 236) — a multidimensional array contributes its
            // elements in row-major order (PG), so flatten before measuring.
            let flat = super::values::flatten_2d(&args[0]);
            let arr0 = flat.as_ref().unwrap_or(&args[0]);
            let Some(len) = array_len(arr0) else {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "array_to_string(): first arg must be array, got {}",
                        crate::conversions::pg_type_name_for_error_opt(args[0].data_type())
                    ),
                });
            };
            let mut pieces: alloc::vec::Vec<alloc::string::String> =
                alloc::vec::Vec::with_capacity(len);
            for i in 0..len {
                match array_element_at(arr0, i).unwrap_or(Value::Null) {
                    // PG drops NULL elements unless a null_string is given.
                    Value::Null => {
                        if let Some(ns) = &null_replacement {
                            pieces.push(ns.clone());
                        }
                    }
                    // The ARRAY rendering, not the scalar one: PG prints a bool
                    // element as `t` / `f`.
                    v => pieces.push(crate::eval::value_to_text_for_array(&v, &ctx.render_style)),
                }
            }
            Ok(Value::text(pieces.join(&delim)))
        }
        "plainto_tsquery" => fts_plainto_tsquery(args, ctx),
        "phraseto_tsquery" => fts_phraseto_tsquery(args, ctx),
        "websearch_to_tsquery" => fts_websearch_to_tsquery(args, ctx),
        "to_tsquery" => fts_to_tsquery(args, ctx),
        // v7.12.2 — ranking functions. mailrs's fallback search
        // query ORDERs BY ts_rank(search_vector, q) DESC.
        "ts_rank" => fts_ts_rank(args),
        // v7.37.17 (17.6 siblings) — index-maintenance probes.
        // GIN / BRIN maintenance functions emitted by autovacuum
        // scripts + cron cleanups. Return 0 (count of pages/rows
        // processed) so scripts complete cleanly.
        "gin_clean_pending_list"
        | "brin_summarize_new_values" => Ok(Value::BigInt(0)),
        // brin_summarize_range / brin_desummarize_range are void.
        // v8.0 — measured: PG types `brin_desummarize_range` void and
        // `brin_summarize_range` integer. One arm answered NULL for both.
        "brin_summarize_range" => Ok(Value::Null),
        "brin_desummarize_range" => Ok(Value::Void),
        // amvalidate(oid) — validates an access-method operator
        // class. Always true for SPG's builtin BTree.
        "amvalidate" => Ok(Value::Bool(true)),
        // gin/gist support probes.
        "gin_cmp_tslexeme" | "gin_compare_jsonb" => Ok(Value::Int(0)),
        // v7.37.17 (17.6 siblings) — FTS introspection helpers.
        // strip(tsvector) removes position/weight info; SPG's
        // tsvector text form is 'word:pos' pairs — strip drops
        // the :pos suffixes.
        "strip" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("strip"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.39 (round 521) — an unknown literal is a TSVECTOR
                // here, as it is everywhere else `strip` is declared to take
                // one. This walked the string and handed back TEXT, so
                // `strip('cat dog')` answered `cat dog` where PG answers
                // `'cat' 'dog'` — the same words, but not a tsvector, so
                // nothing downstream could treat it as one.
                Value::Text(s) => {
                    let lexemes = crate::eval::decode_tsvector_external(s)?;
                    Ok(Value::TsVector(
                        lexemes
                            .into_iter()
                            .map(|l| spg_storage::TsLexeme {
                                word: l.word,
                                positions: alloc::vec::Vec::new(),
                                weight: 0,
                            })
                            .collect(),
                    ))
                }
                // v7.38 (read01 P6.30) — strip a real tsvector value: drop
                // every lexeme's positions and weight, keeping just the words.
                Value::TsVector(lexemes) => {
                    let stripped: alloc::vec::Vec<spg_storage::TsLexeme> = lexemes
                        .iter()
                        .map(|l| spg_storage::TsLexeme {
                            word: l.word.clone(),
                            positions: alloc::vec::Vec::new(),
                            weight: 0,
                        })
                        .collect();
                    Ok(Value::TsVector(stripped))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "strip() needs tsvector text, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // tsvector_length / length(tsvector) — count distinct
        // lexemes. SPG's length() handles text; this named form
        // counts whitespace-separated lexemes.
        "tsvector_length" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("tsvector_length"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::TsVector(lexemes) => {
                    Ok(Value::Int(i32::try_from(lexemes.len()).unwrap_or(i32::MAX)))
                }
                Value::Text(s) => {
                    Ok(Value::Int(s.split_whitespace().count() as i32))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "tsvector_length() needs tsvector text, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // numnode(tsquery) — count lexeme + operator nodes.
        // Approximation: count words + explicit operators.
        "numnode" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("numnode"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.38 (read01 P6.31) — a real tsquery value: count each
                // lexeme and each operator node exactly (PG's numnode).
                Value::TsQuery(ast) => Ok(Value::Int(count_tsquery_nodes(ast))),
                Value::Text(s) => {
                    let words = s
                        .split(|c: char| c.is_whitespace() || c == '&' || c == '|' || c == '!' || c == '(' || c == ')')
                        .filter(|w| !w.is_empty())
                        .count();
                    let ops = s.chars().filter(|c| matches!(c, '&' | '|' | '!')).count();
                    Ok(Value::Int((words + ops) as i32))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "numnode() needs tsquery text, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // querytree(tsquery) — the indexable part of the query.
        // SPG's simple form returns the input minus negated terms.
        "querytree" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("querytree"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.38 (read01 P6.31) — a real tsquery value: return its
                // GIN-indexable part (PG's querytree), formatted as text.
                Value::TsQuery(ast) => match querytree_indexable(ast) {
                    Some(q) => Ok(Value::text(super::textsearch::format_tsquery(&q))),
                    None => Ok(Value::text::<String>("T".into())),
                },
                Value::Text(s) => {
                    // Drop '!term' segments.
                    let kept: alloc::vec::Vec<&str> = s
                        .split_whitespace()
                        .filter(|w| !w.starts_with('!'))
                        .collect();
                    if kept.is_empty() {
                        Ok(Value::text::<String>("T".into()))
                    } else {
                        Ok(Value::text(kept.join(" ")))
                    }
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "querytree() needs tsquery text, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        "ts_rank_cd" => fts_ts_rank_cd(args),
        // ts_delete(tsvector, lexeme) / ts_delete(tsvector, text[])
        // — remove the given lexeme(s). SPG tsvector text form is
        // 'word:pos' pairs; match on the word part.
        "ts_delete" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("ts_delete"), types: arg_type_list(args) });
            }
            let targets: alloc::vec::Vec<alloc::string::String> = match &args[1]
            {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => alloc::vec![s.as_ref().into()],
                Value::TextArray(items) => {
                    items.iter().flatten().cloned().collect()
                }
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "ts_delete() needs lexeme text or text[], got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            // v7.38 (read01 P6.30) — accept a real tsvector value (filter its
            // lexemes) as well as the text form.
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::TsVector(lexemes) => {
                    let kept: alloc::vec::Vec<spg_storage::TsLexeme> = lexemes
                        .iter()
                        .filter(|l| !targets.iter().any(|t| t.as_str() == l.word.as_str()))
                        .cloned()
                        .collect();
                    Ok(Value::TsVector(kept))
                }
                Value::Text(s) => {
                    let kept: alloc::vec::Vec<&str> = s
                        .split_whitespace()
                        .filter(|lexeme| {
                            let word = match lexeme.split_once(':') {
                                Some((w, _)) => w,
                                None => lexeme,
                            };
                            !targets.iter().any(|t| t == word)
                        })
                        .collect();
                    Ok(Value::text(kept.join(" ")))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "ts_delete() needs tsvector text, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // ts_filter(tsvector, weights) — keep only lexemes that have
        // at least one position tagged with one of the given weight
        // letters (A/B/C/D). Weights arrive as text like '{a,b}' or
        // a TextArray.
        "ts_filter" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("ts_filter"), types: arg_type_list(args) });
            }
            let vec_text = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.as_ref(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "ts_filter() needs tsvector text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let weights: alloc::vec::Vec<char> = match &args[1] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s
                    .chars()
                    .filter(|c| c.is_ascii_alphabetic())
                    .map(|c| c.to_ascii_uppercase())
                    .collect(),
                Value::TextArray(items) => items
                    .iter()
                    .flatten()
                    .filter_map(|s| s.chars().next())
                    .map(|c| c.to_ascii_uppercase())
                    .collect(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "ts_filter() needs weight char[], got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if weights.iter().any(|c| !matches!(c, 'A'..='D')) {
                return Err(EvalError::TypeMismatch {
                    detail: "ts_filter(): weights must be A, B, C or D".into(),
                });
            }
            let kept: alloc::vec::Vec<&str> = vec_text
                .split_whitespace()
                .filter(|lexeme| match lexeme.split_once(':') {
                    Some((_, positions)) => {
                        positions.split(',').any(|pos| {
                            match pos.chars().last() {
                                Some(c) if c.is_ascii_alphabetic() => weights
                                    .contains(&c.to_ascii_uppercase()),
                                // Unweighted position = weight D.
                                _ => weights.contains(&'D'),
                            }
                        })
                    }
                    // No positions at all = weight D.
                    None => weights.contains(&'D'),
                })
                .collect();
            Ok(Value::text(kept.join(" ")))
        }
        // tsquery_phrase(q1, q2[, distance]) — combine two tsqueries
        // into a phrase query: q1 <-> q2, or q1 <N> q2.
        // tsvector_to_array(tsvector) — lexemes as text[], positions
        // dropped. PG returns them sorted; SPG's tsvector text form
        // is already sorted at construction, but sort defensively so
        // hand-written literals round-trip like PG.
        "tsvector_to_array" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("tsvector_to_array"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                // v7.39 (read01 round 43) — accept a real tsvector value,
                // not only its text form (mirrors the tsquery_phrase fix).
                Value::TsVector(lexemes) => {
                    let mut words: alloc::vec::Vec<alloc::string::String> =
                        lexemes.iter().map(|l| l.word.clone()).collect();
                    words.sort();
                    words.dedup();
                    Ok(Value::TextArray(words.into_iter().map(Some).collect()))
                }
                Value::Text(s) => {
                    let mut words: alloc::vec::Vec<alloc::string::String> = s
                        .split_whitespace()
                        .map(|lexeme| match lexeme.split_once(':') {
                            Some((word, _)) => word.into(),
                            None => lexeme.into(),
                        })
                        .collect();
                    words.sort();
                    words.dedup();
                    Ok(Value::TextArray(
                        words.into_iter().map(Some).collect(),
                    ))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "tsvector_to_array() needs tsvector text, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // array_to_tsvector(text[]) — lexemes joined into a
        // position-less tsvector. PG sorts + dedups and rejects
        // NULL elements.
        "array_to_tsvector" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("array_to_tsvector"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::TextArray(items) => {
                    let mut words: alloc::vec::Vec<alloc::string::String> =
                        alloc::vec::Vec::with_capacity(items.len());
                    for item in items {
                        match item {
                            Some(w) => words.push(w.clone()),
                            None => {
                                return Err(EvalError::TypeMismatch {
                                    detail:
                                        "array_to_tsvector(): lexeme array may not contain nulls"
                                            .into(),
                                });
                            }
                        }
                    }
                    words.sort();
                    words.dedup();
                    // v7.39 (read01 round 43) — return a real tsvector value
                    // (position-less lexemes) so it renders canonically
                    // ('brown' 'quick'), not as bare space-joined text.
                    let lexemes: alloc::vec::Vec<spg_storage::TsLexeme> = words
                        .into_iter()
                        .map(|w| spg_storage::TsLexeme {
                            word: w,
                            positions: alloc::vec::Vec::new(),
                            weight: 0,
                        })
                        .collect();
                    Ok(Value::TsVector(lexemes))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "array_to_tsvector() needs text[], got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // get_current_ts_config() — the default_text_search_config
        // GUC. SPG's FTS pipeline is the PG 'english' simple path.
        "get_current_ts_config" => {
            Ok(Value::text::<String>("english".into()))
        }
        // ts_lexize(dict, token) — run one token through a dictionary.
        // v7.39 (read01 round 43): the 'english_stem' snowball dict
        // lowercases, drops english stopwords (→ empty array {}), and
        // Porter-stems the rest; the 'simple' dict only lowercases.
        // Both return a 1-element array for a surviving lexeme and the
        // empty array for a stopword / empty token (PG never returns
        // NULL from snowball/simple — those always recognise the token).
        "ts_lexize" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("ts_lexize"), types: arg_type_list(args) });
            }
            match (&args[0], &args[1]) {
                (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
                (Value::Text(dict), Value::Text(token)) => {
                    // v7.39 (round 650) — resolve the DICTIONARY by name
                    // instead of sniffing for a substring.
                    //
                    // `dict.contains("english")` meant every name SPG does
                    // not have behaved like `simple`: `ts_lexize(
                    // 'french_stem', 'renards')` answered `{renards}` where
                    // PG stems it to `{renard}`, and `ts_lexize(
                    // 'nosuchdict', 'x')` answered `{x}` where PG raises
                    // 42704. A silent wrong answer for every dictionary in
                    // PG's catalog that SPG has not implemented.
                    //
                    // The accepted set is measured, not assumed: PG takes
                    // `simple` and `english_stem`, case-insensitively and
                    // with an optional `pg_catalog.` qualifier, and
                    // REFUSES `english` — that is a configuration name, not
                    // a dictionary. SPG has exactly these two.
                    let key = dict
                        .trim()
                        .trim_start_matches("pg_catalog.")
                        .to_ascii_lowercase();
                    let is_english = match key.as_str() {
                        "english_stem" => true,
                        "simple" => false,
                        _ => {
                            return Err(EvalError::TypeMismatch {
                                detail: alloc::format!(
                                    "text search dictionary \"{dict}\" does not exist"
                                ),
                            });
                        }
                    };
                    let lower = token.to_lowercase();
                    if is_english {
                        if lower.is_empty() || crate::fts::is_english_stopword(&lower) {
                            return Ok(Value::TextArray(alloc::vec::Vec::new()));
                        }
                        let stem = crate::fts::porter_stem(&lower);
                        if stem.is_empty() {
                            Ok(Value::TextArray(alloc::vec::Vec::new()))
                        } else {
                            Ok(Value::TextArray(alloc::vec![Some(stem)]))
                        }
                    } else if lower.is_empty() {
                        Ok(Value::TextArray(alloc::vec::Vec::new()))
                    } else {
                        Ok(Value::TextArray(alloc::vec![Some(lower)]))
                    }
                }
                _ => Err(EvalError::TypeMismatch {
                    detail: "ts_lexize() takes 2 TEXT args".into(),
                }),
            }
        }
        "tsquery_phrase" => {
            if args.len() != 2 && args.len() != 3 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("tsquery_phrase"), types: arg_type_list(args) });
            }
            // v7.39 (read01 tsquery) — accept a TsQuery value (rendered)
            // or its text form.
            let ast_of = |v: &Value<'_>| -> Result<Option<spg_storage::TsQueryAst>, EvalError> {
                Ok(match v {
                    Value::Null => None,
                    Value::TsQuery(ast) => Some(ast.clone()),
                    Value::Text(s) => {
                        Some(super::textsearch::decode_tsquery_external(s.as_ref())?)
                    }
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "tsquery_phrase() needs tsquery, got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                })
            };
            let (Some(a1), Some(a2)) = (ast_of(&args[0])?, ast_of(&args[1])?) else {
                return Ok(Value::Null);
            };
            let distance = match args.get(2) {
                None => 1i64,
                Some(Value::Null) => return Ok(Value::Null),
                Some(Value::Int(n)) => i64::from(*n),
                Some(Value::SmallInt(n)) => i64::from(*n),
                Some(Value::BigInt(n)) => *n,
                Some(other) => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "tsquery_phrase() distance must be integer, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let dist = u16::try_from(distance).map_err(|_| EvalError::TypeMismatch {
                detail: alloc::format!("tsquery_phrase(): distance {distance} out of range"),
            })?;
            Ok(Value::TsQuery(spg_storage::TsQueryAst::Phrase {
                left: alloc::boxed::Box::new(a1),
                right: alloc::boxed::Box::new(a2),
                distance: dist,
            }))
        }
        // v7.14.0 — PG dump preamble emits
        // `SELECT pg_catalog.set_config('search_path', '', false);`
        // and friends. SPG is single-schema; accept-as-no-op
        // returning either the new value or NULL.
        "set_config" => Ok(args
            .get(1)
            .cloned()
            .map(Value::into_owned)
            .unwrap_or(Value::Null)),
        // v7.37.17 (17.6 siblings) — current_setting(name [, missing_ok])
        // returns the current value of a GUC. Real widening: for
        // the driver-probed defaults callers rely on, return
        // sensible PG defaults instead of empty text. missing_ok
        // is honored — when true, unknown params return NULL
        // (matches PG); when false / omitted, error but we're
        // permissive and return empty text so probes complete.
        // v7.39 (round 331, V50) — `@@var` in an expression. The parser
        // lowers `SELECT @@autocommit` (and the `@@session.` / `@@global.`
        // spellings) to this. MySQL clients read session variables this
        // way at handshake; it used to be a parse error.
        //
        // MariaDB 11 measured: a value the session SET wins, the MySQL
        // variables below carry their server defaults, and an unknown name
        // is `ERROR 1193 (HY000) Unknown system variable 'x'`.
        // v7.39 (round 430) — a MySQL USER variable (`@x`, ONE at-sign). Its
        // own per-session namespace, nothing to do with the `@@` settings
        // below: an unset one reads NULL rather than raising, which is what
        // makes `SELECT @never_set` legal in MariaDB. Without an engine (a
        // bare expression evaluation) there is no session to read.
        "__spg_user_var" => {
            let Some(Value::Text(name)) = args.first() else {
                return Ok(Value::Null);
            };
            Ok(ctx.engine.map_or(Value::Null, |engine| {
                engine
                    .user_var(&name.to_ascii_lowercase())
                    .cloned()
                    .unwrap_or(Value::Null)
            }))
        }
        "__spg_session_var" => {
            let Some(Value::Text(name)) = args.first() else {
                return Ok(Value::Null);
            };
            let raw = name.to_ascii_lowercase();
            // `@@global.x` reads the server default, never this session's
            // override — measured on MariaDB 11.
            let global = raw.starts_with("global.");
            let lname = raw
                .strip_prefix("session.")
                .or_else(|| raw.strip_prefix("global."))
                .unwrap_or(&raw)
                .to_string();
            if !global
                && let Some(gucs) = ctx.session_gucs
                && let Some(v) = gucs.get(lname.as_str())
            {
                // v7.40.11 — `SET character_set_results = NULL` records
                // the empty string (see `session.rs::set_session_param`
                // for why that marker is unambiguous), and MySQL answers
                // SQL NULL for it on this surface: measured on 9.7.2,
                // `@@character_set_results IS NULL` is 1 while
                // `SHOW VARIABLES` renders an empty value. Returning the
                // empty string here would tell a client the results are
                // transcoded to a charset with no name.
                if v.is_empty() && lname == "character_set_results" {
                    return Ok(Value::Null);
                }
                return Ok(Value::text(v.clone()));
            }
            // v7.38.18 (C12) — `@@warning_count` is LIVE, not a constant
            // like the rest of this table, so it returns before it. Both
            // copies of this table get it: one would have been the same
            // defect at the other spelling.
            //
            // MySQL clears the diagnostics area at the start of the next
            // warning-generating statement; reading it here does not, so
            // a client may ask twice.
            // v7.39 — LIVE, and it returns before the constant table for the
            // same reason `warning_count` does. Three surfaces answered this
            // one question with three separate literals and two of them
            // disagreed with the engine: this said `READ-COMMITTED` while
            // `SHOW VARIABLES` said `REPEATABLE-READ` and the engine ran
            // read committed. A client that trusts the wrong one assumes a
            // snapshot it does not have. All three now ask `IsolationLevel`.
            //
            // `tx_isolation` is gone from the table on purpose: MySQL 8.0.3
            // REMOVED that spelling, and 9.7.2 answers `Unknown system
            // variable 'tx_isolation'` on `@@` and zero rows on SHOW
            // (measured) — the same defect class as `have_ssl`.
            if lname == "transaction_isolation"
                && let Some(e) = ctx.engine
            {
                return Ok(Value::text(alloc::string::String::from(
                    e.current_isolation_level().as_mysql_str(),
                )));
            }
            // v7.40.11 — the SESSION default, which is the question
            // MySQL's variable of this name asks; see the entry in
            // `show.rs` for the measurements that separate it from
            // PostgreSQL's same-named one, which `current_setting`
            // answers with `transaction_read_only()` further down.
            //
            // Connector/J reads this before EVERY statement, to decide
            // whether the connection may be routed read-only, so an
            // engine that does not answer it cannot run a single JDBC
            // query.
            if lname == "transaction_read_only"
                && let Some(e) = ctx.engine
            {
                return Ok(Value::text::<String>(
                    if e.default_read_only() { "1" } else { "0" }.into(),
                ));
            }
            if lname == "warning_count" {
                let n = ctx.engine.map_or(0, crate::Engine::mysql_warning_count);
                return Ok(Value::BigInt(n as i64));
            }
            let val = match lname.as_str() {
                // v7.40.11 — everything this arm used to spell out by
                // hand now comes from `mysql_vars::CONSTANT`, which
                // `SHOW VARIABLES` renders from as well. The two were
                // separate tables and drifted every release; the reason
                // that mattered is in `show.rs` — measured, Connector/J
                // could not open a connection at all.
                //
                // What stays here is what this surface COMPUTES.
                //
                // v7.40.11 — one session has ONE zone, and this said
                // otherwise. The lookup above prefers the session's own
                // value, so `SET time_zone = 'Asia/Tokyo'` was found and
                // answered. The PostgreSQL spelling writes the same zone
                // under the canonical name `timezone`, which the old
                // constant never consulted — so `-c TimeZone=Asia/Tokyo`
                // and `SET TimeZone` moved the zone the engine actually
                // uses while a MySQL client reading `@@time_zone` was
                // told `SYSTEM`. Measured: `current_setting('TimeZone')`
                // answered `Asia/Tokyo` in the same session.
                //
                // `SYSTEM` stays the answer when nothing has set one,
                // which is MySQL 9.7.2's own default (measured) and what
                // every mysqldump preamble reads back on its fifth line.
                "time_zone" => {
                    return Ok(Value::text(
                        ctx.engine
                            .and_then(|e| e.session_param("timezone"))
                            .map_or_else(
                                || alloc::string::String::from("SYSTEM"),
                                alloc::string::ToString::to_string,
                            ),
                    ));
                }
                // v7.39.2 — live, and truthful. It said `0`, which claims
                // names are compared with case and stored as written;
                // SPG folds an unquoted one, so `0` was never right for
                // a MySQL session. `1` is MySQL's own name for what SPG
                // does — compare without case — and the resolution now
                // matches the report.
                "lower_case_table_names" => {
                    if ctx.engine.is_some_and(crate::Engine::folds_relation_names) {
                        "1"
                    } else {
                        "0"
                    }
                }
                // MariaDB-only: MySQL 9.7.2 has no such variable
                // (measured — zero rows on both surfaces), so it is
                // deliberately absent from the inventory that
                // `SHOW VARIABLES` lists, and answered here only because
                // a MariaDB mysqldump preamble reads it back.
                "note_verbosity" => "basic,explain",
                _ => {
                    if let Some(v) = crate::mysql_vars::constant(&lname) {
                        return Ok(Value::text::<String>(v.at_at().into()));
                    }
                    // v7.39 — `have_ssl` was REMOVED in MySQL 8.0.26 and
                    // MySQL 9.7.2 answers nothing for it on either
                    // surface (measured). SPG answered `YES` for a
                    // variable the engine it claims to be does not have;
                    // a client that asks now gets the same "unknown
                    // system variable" it would get from MySQL.
                    // `performance_schema` and `SHOW STATUS` are where
                    // TLS state lives in 8.0+. `tx_isolation` is gone
                    // for the same reason: MySQL 8.0.3 REMOVED that
                    // spelling and 9.7.2 answers `Unknown system
                    // variable 'tx_isolation'` on `@@` and zero rows on
                    // SHOW (measured).
                    //
                    // Fall through to the PG GUC inventory, so
                    // `@@server_version` and friends still answer — but
                    // ONLY for a name it actually knows. MariaDB answers an
                    // unknown one with `Unknown system variable 'x'`, and
                    // `current_setting` would have returned an empty
                    // string, which reads as "set to nothing".
                    let known = crate::system_catalog::canonical_gucs()
                        .iter()
                        .any(|g| g.0.eq_ignore_ascii_case(&lname));
                    if !known {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!("Unknown system variable '{lname}'"),
                        });
                    }
                    return apply_function_dispatch(
                        "current_setting",
                        &[Value::text(lname.clone()), Value::Bool(false)],
                        ctx,
                    );
                }
            };
            Ok(Value::text::<String>(val.into()))
        }
        "current_setting" => {
            if args.is_empty() || args.len() > 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("current_setting"), types: arg_type_list(args) });
            }
            let name = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "current_setting(): needs text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let missing_ok = if args.len() == 2 {
                matches!(&args[1], Value::Bool(true))
            } else {
                false
            };
            let lname = name.to_ascii_lowercase();
            // A value written with SET / set_config wins over the static
            // default (PG: `SET application_name = 'x'` then
            // current_setting('application_name') → 'x'). Custom
            // namespaced GUCs (`app.user_id`) only live here.
            if let Some(gucs) = ctx.session_gucs
                && let Some(v) = gucs.get(lname.as_str())
            {
                return Ok(Value::text(v.clone()));
            }
            // v7.38.18 (C12) — `@@warning_count` is LIVE, not a constant
            // like the rest of this table, so it returns before it. Both
            // copies of this table get it: one would have been the same
            // defect at the other spelling.
            //
            // MySQL clears the diagnostics area at the start of the next
            // warning-generating statement; reading it here does not, so
            // a client may ask twice.
            if lname == "warning_count" {
                let n = ctx.engine.map_or(0, crate::Engine::mysql_warning_count);
                return Ok(Value::BigInt(n as i64));
            }
            // v7.39 — PG guarantees `current_setting('x')` and `SHOW x`
            // give the same answer, and for this name the answer is the
            // LIVE level. Measured on PG 18.6: inside
            // `BEGIN ISOLATION LEVEL SERIALIZABLE` both report
            // `serializable`. SPG's `SHOW` handler already read the live
            // level; this one returned the literal `read committed`, so
            // the two disagreed the moment a transaction asked for
            // anything else — a silent wrong answer to a question about
            // what guarantees the client is running under.
            if lname == "transaction_isolation"
                && let Some(e) = ctx.engine
            {
                return Ok(Value::text(alloc::string::String::from(
                    e.current_isolation_level().as_pg_str(),
                )));
            }
            // v7.39 — its sibling, live for the same reason.
            if lname == "transaction_read_only"
                && let Some(e) = ctx.engine
            {
                return Ok(Value::text(alloc::string::String::from(
                    if e.transaction_read_only() { "on" } else { "off" },
                )));
            }
            let val = match lname.as_str() {
                "server_version" => crate::PG_SERVER_VERSION,
                "server_version_num" => crate::PG_SERVER_VERSION_NUM,
                "server_encoding" => "UTF8",
                "client_encoding" => "UTF8",
                "lc_collate" => "C.UTF-8",
                "lc_ctype" => "C.UTF-8",
                "lc_messages" => "C",
                "lc_monetary" => "C",
                "lc_numeric" => "C",
                "lc_time" => "C",
                "timezone" | "time zone" => "UTC",
                "datestyle" | "date_style" => "ISO, MDY",
                "intervalstyle" | "interval_style" => "postgres",
                "search_path" => "\"$user\", public",
                "default_transaction_isolation" => "read committed",
                "standard_conforming_strings" => "on",
                "check_function_bodies" => "on",
                "row_security" => "on",
                "bytea_output" => "hex",
                "xmloption" => "content",
                "application_name" => "",
                "backslash_quote" => "safe_encoding",
                _ => {
                    // v7.39 (round 204) — a recognised GUC that was never
                    // SET reads its boot default (PG: `current_setting
                    // ('work_mem')` → '4MB' on a fresh session). The
                    // canonical table is the same source pg_settings and
                    // SHOW use, so all three agree.
                    if let Some((_, boot, _, _, _)) = crate::system_catalog::canonical_gucs()
                        .iter()
                        .find(|(n, ..)| n.eq_ignore_ascii_case(&lname))
                    {
                        return Ok(Value::text::<String>((*boot).into()));
                    }
                    // v7.39 (round 534) — a parameter PG18 knows but SPG
                    // does not model reports its compiled-in default,
                    // not an empty string. `current_setting('block_size')`
                    // answered `''` where PG answers `8192`, which is
                    // neither the value nor an error the caller can
                    // branch on.
                    if let Some(boot) = crate::guc_catalog::guc_boot_value(&lname) {
                        return Ok(Value::text::<String>(boot.into()));
                    }
                    if missing_ok {
                        return Ok(Value::Null);
                    }
                    // v7.38 (read01, T26) — a namespaced custom GUC (`myapp.x`)
                    // that was never SET does not exist; PG errors rather than
                    // returning empty.
                    //
                    // v7.39 — and so does a non-dotted name PG has never
                    // heard of. The empty string here was the safe answer
                    // while SPG's inventory was partial; it no longer is
                    // (`pg_settings` carries the same 399 names PG 18.6
                    // does), and it meant a mistyped parameter read back
                    // as "set to nothing" instead of erroring. Same list
                    // `SET` consults, so the two cannot disagree.
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "unrecognized configuration parameter \"{name}\""
                        ),
                    });
                }
            };
            Ok(Value::text::<String>(val.into()))
        }
        // PG `pg_catalog.*` discovery / cast helpers commonly
        // emitted by ORMs probing the server. Accept-as-no-op
        // with sensible defaults so the dump preamble doesn't
        // fail. `pg_get_serial_sequence` returns NULL (no
        // sequence — SPG has AUTO_INCREMENT instead).
        // pg_get_indexdef(index [, col, pretty]) — REAL: rebuilt
        // from live catalog state, same construction the pg_indexes
        // view uses. Name input (regclass text) resolves; numeric
        // oids can't map (synthetic) → NULL. The 3-arg column form
        // returns the indexed column's name when col > 0.
        "pg_get_indexdef" => {
            let Some(cat) = ctx.catalog else {
                return Ok(Value::Null);
            };
            // Resolve a pg_class/pg_index OID to the index name by
            // replaying synth_pg_index_raw's assignment (100000 + the
            // running index count over table_names()), so the reverse
            // tracks the forward exactly. A name arg is used directly.
            let resolved: String;
            // 9.0.2 (C9) — an OID names one index; keep the entry it names
            // instead of turning it into a name and searching again. Two
            // schemas can each hold an index called `t_v`, and the search
            // by name found `public`'s for both: `pg_dump` wrote `CREATE
            // INDEX t_v ON public.t` twice and the restore stopped on
            // `relation "t_v" already exists` (sentori, 9.0.1).
            let mut by_oid: Option<crate::system_catalog::CatalogIndex> = None;
            let name_arg: &str = match args.first() {
                None | Some(Value::Null) => return Ok(Value::Null),
                Some(Value::Text(s)) => s.as_ref(),
                Some(Value::Int(_) | Value::BigInt(_) | Value::SmallInt(_)) => {
                    let oid = match &args[0] {
                        Value::Int(n) => i64::from(*n),
                        Value::BigInt(n) => *n,
                        Value::SmallInt(n) => i64::from(*n),
                        _ => unreachable!(),
                    };
                    // v7.40.11 — read the list the forward direction
                    // PRODUCES, rather than replaying the count and
                    // getting it wrong. `catalog_indexes` is what assigns
                    // the OIDs `pg_index` and `pg_class` report: it walks
                    // `visible_relation_keys()` and SKIPS the probe indexes
                    // SPG derives for a constraint's non-leading columns,
                    // which PostgreSQL has no equivalent of. This replay
                    // walked `table_names()` and skipped nothing, so every
                    // derived index shifted the mapping by one and the
                    // function described a NEIGHBOURING table's index:
                    //
                    //   release_artifacts_pkey -> CREATE UNIQUE INDEX
                    //                             releases_pkey ON
                    //                             public.releases (id)
                    //
                    // The `relname` beside it came from pg_class and was
                    // right, so nothing reading a schema back could
                    // notice. It also let this name one of the derived
                    // indexes, which `pg_index` does not list at all.
                    let Some(entry) = crate::system_catalog::catalog_indexes(cat)
                        .into_iter()
                        .find(|ci| ci.oid == oid)
                    else {
                        return Ok(Value::Null);
                    };
                    resolved = entry.name.clone();
                    by_oid = Some(entry);
                    resolved.as_str()
                }
                // v7.39 (round 337, V62) — an index name now resolves to a
                // real oid, so `'ix'::regclass` arrives as RegClass rather
                // than falling through as text. It carries the name.
                Some(Value::RegClass(oid, n)) => {
                    // 9.0.2 — and its OID, which names it exactly.
                    by_oid = crate::system_catalog::catalog_indexes(cat)
                        .into_iter()
                        .find(|ci| ci.oid == *oid);
                    resolved = n.to_string();
                    resolved.as_str()
                }
                Some(_) => return Ok(Value::Null),
            };
            // 9.0.1 (C9) — a written name becomes the KEY the registries are
            // keyed by. Stripping only a leading `public.` is the
            // single-schema rule, under which every `sa.x` missed.
            let bare = spg_sql::namespace::key_from_text(name_arg);
            let bare = bare.as_str();
            let col_no = match args.get(1) {
                Some(Value::Int(n)) => i64::from(*n),
                Some(Value::BigInt(n)) => *n,
                Some(Value::SmallInt(n)) => i64::from(*n),
                _ => 0,
            };
            // v7.39 (read01 round 83) — the full statement form was a
            // second, poorer copy of the renderer: it ignored the index
            // EXPRESSION (so `lower(name)` came back as `name`) and the
            // constraint-backing check (so a primary key printed
            // `CREATE INDEX`, not `CREATE UNIQUE INDEX`).
            // v7.40.11 — and it searched STORAGE for the name, where a
            // constraint's own index does not appear under the name the
            // catalog reports for it. `pg_index` lists `t_a_b_key`;
            // storage calls the B-tree behind it `t_a_key_0_0`, so the
            // search found nothing and the function answered NULL for
            // every table-level UNIQUE. One enumeration answers both
            // which object this is and how to spell it.
            let Some(ci) = by_oid.or_else(|| {
                crate::system_catalog::catalog_indexes(cat)
                    .into_iter()
                    .find(|ci| ci.name == bare)
            }) else {
                return Ok(Value::Null);
            };
            let Some(t) = cat.get_written(&ci.table, true) else {
                return Ok(Value::Null);
            };
            if col_no > 0 {
                // Column form: the N-th (1-based) key column.
                let col_at = |pos: usize| -> String {
                    t.schema()
                        .columns
                        .get(pos)
                        .map_or_else(|| String::from("?"), |c| c.name.clone())
                };
                let n = (col_no - 1) as usize;
                // 9.0.0 — an expression part is its expression, rendered as
                // the whole definition renders it; this answered the first
                // column the expression reads (`a` for `lower(a || b)`).
                if ci.is_storage
                    && let Some(idx) = t.indices().iter().find(|i| i.name == ci.name)
                {
                    if n > idx.extra_column_positions.len() {
                        return Ok(Value::Null);
                    }
                    return Ok(Value::text(crate::system_catalog::render_index_part(
                        t,
                        idx,
                        cat,
                        public_hidden_in(ctx).then_some(cat),
                        n,
                        true,
                    )));
                }
                let col_names: Vec<String> = ci.columns.iter().map(|&p| col_at(p)).collect();
                return Ok(col_names
                    .get(n)
                    .map_or(Value::Null, |c| Value::text(c.clone())));
            }
            // v7.39 (round 311) — the third argument asks for PG's
            // pretty form. 9.0.0 — and it is answered; it used to be
            // read and ignored, so `pg_get_indexdef(oid, 0, true)`
            // returned the plain string.
            let pretty = matches!(args.get(2), Some(Value::Bool(true)));
            Ok(Value::text(crate::system_catalog::catalog_indexdef_in(
                cat,
                t,
                &ci,
                public_hidden_in(ctx).then_some(cat),
                pretty,
            )))
        }
        // pg_get_constraintdef(conname [, pretty]) — REAL for
        // PK / UNIQUE / FK: rebuilt from live catalog state using
        // the same naming convention synth_pg_constraint emits
        // ({t}_pkey / {t}_uniq{i} / fk.name-or-{t}_fk{i}).
        // Numeric-oid input can't map (synthetic) → NULL.
        "pg_get_constraintdef" => {
            let Some(cat) = ctx.catalog else {
                return Ok(Value::Null);
            };
            // v7.39 (round 311, V32) — the optional second argument.
            // Only the CHECK body differs between the two forms; PG
            // renders NOT NULL / FK / PK / UNIQUE identically either way
            // (measured), so nothing else consults this.
            let pretty = matches!(args.get(1), Some(Value::Bool(true)));
            // The name is either given directly (Text) or reached through
            // a pg_constraint OID. SPG has no OID space, so resolve the
            // OID against the pg_constraint synth view itself — its OID
            // assignment is the single source of truth, so the reverse
            // can never drift from the forward.
            let resolved: String;
            // 9.0.2 (C9) — an OID names one constraint of ONE table; the
            // search below is confined to that table. It searched every
            // table by the constraint's name, and two schemas can each
            // hold a `t_pkey`.
            let mut only_table: Option<String> = None;
            let name_arg: &str = match args.first() {
                None | Some(Value::Null) => return Ok(Value::Null),
                Some(Value::Text(s)) => s.as_ref(),
                Some(Value::Int(_) | Value::BigInt(_) | Value::SmallInt(_)) => {
                    let oid = match &args[0] {
                        Value::Int(n) => i64::from(*n),
                        Value::BigInt(n) => *n,
                        Value::SmallInt(n) => i64::from(*n),
                        _ => unreachable!(),
                    };
                    let (_, rows) = crate::system_catalog::synth_pg_constraint(cat);
                    let Some(row) = rows
                        .iter()
                        .find(|r| matches!(r.values.first(), Some(Value::BigInt(n)) if *n == oid))
                    else {
                        return Ok(Value::Null);
                    };
                    // 8.0.3 — a domain's constraint (`contypid` set).
                    if let (Some(Value::BigInt(typid)), Some(Value::Text(conname))) =
                        (row.values.get(9), row.values.get(1))
                        && *typid != 0
                    {
                        return Ok(crate::system_catalog::domain_constraint_def(
                            cat,
                            *typid,
                            conname,
                            public_hidden_in(ctx),
                        )
                        .map_or(Value::Null, Value::text));
                    }
                    match row.values.get(1) {
                        Some(Value::Text(s)) => resolved = s.to_string(),
                        _ => return Ok(Value::Null),
                    }
                    if let Some(Value::BigInt(conrelid)) = row.values.get(8) {
                        only_table =
                            crate::system_catalog::relation_key_for_oid(cat, *conrelid);
                    }
                    resolved.as_str()
                }
                Some(_) => return Ok(Value::Null),
            };
            let bare = name_arg.trim_matches('"');
            for key in cat.table_names() {
                if only_table.as_ref().is_some_and(|k| *k != key) {
                    continue;
                }
                let Some(t) = cat.get_written(&key, true) else { continue };
                // 9.0.2 (C9) — a constraint is named after the table's
                // BARE name, as `synth_pg_constraint` names it; building
                // it from the key matched nothing for a table in a schema,
                // and its definition came back empty.
                let Some(tname) = cat.listed_name(&key).map(String::from) else {
                    continue;
                };
                let cols = &t.schema().columns;
                let col_name_at = |pos: usize| -> String {
                    cols.get(pos).map_or_else(
                        || alloc::format!("col{pos}"),
                        |c| c.name.clone(),
                    )
                };
                for uc in t.schema().uniqueness_constraints.iter() {
                    let names: alloc::vec::Vec<String> =
                        uc.columns.iter().map(|&p| col_name_at(p)).collect();
                    // v7.39 (round 290) — call the shared helper rather
                    // than re-deriving the name here. This inline copy is
                    // how the deparse and the views drifted: the helper
                    // honours a DECLARED constraint name and this did not.
                    let conname = crate::system_catalog::pg_unique_conname(t, uc, &tname);
                    if conname != bare {
                        continue;
                    }
                    let kw = if uc.is_primary_key {
                        "PRIMARY KEY"
                    } else {
                        "UNIQUE"
                    };
                    return Ok(Value::text(alloc::format!(
                        "{kw} ({})",
                        names.join(", ")
                    )));
                }
                for fk in t.schema().foreign_keys.iter() {
                    // v7.39 (round 290) — name the constraint the way
                    // `synth_pg_constraint` does. This fell back to
                    // `{t}_fk{i}` while the view reports PG's
                    // `{t}_{col}_fkey`, so the lookup never matched and
                    // EVERY foreign key deparsed to an empty string —
                    // the comment on the uniqueness arm above promises
                    // exactly this alignment, and the FK arm did not
                    // keep it.
                    let conname = crate::system_catalog::pg_fk_conname(t, fk, &tname);
                    if conname != bare {
                        continue;
                    }
                    let local: alloc::vec::Vec<String> = fk
                        .local_columns
                        .iter()
                        .map(|&p| col_name_at(p))
                        .collect();
                    let parent_names: alloc::vec::Vec<String> =
                        match ctx.catalog.and_then(|c| c.get(&fk.parent_table))
                        {
                            Some(parent) => fk
                                .parent_columns
                                .iter()
                                .map(|&p| {
                                    parent.schema().columns.get(p).map_or_else(
                                        || alloc::format!("col{p}"),
                                        |c| c.name.clone(),
                                    )
                                })
                                .collect(),
                            None => fk
                                .parent_columns
                                .iter()
                                .map(|p| alloc::format!("col{p}"))
                                .collect(),
                        };
                    let mut def = alloc::format!(
                        "FOREIGN KEY ({}) REFERENCES {}({})",
                        local.join(", "),
                        // 9.0.2 (C9) — the parent written by its OWN schema:
                        // prefixing `public.` onto its key wrote
                        // `REFERENCES public.sa`.
                        crate::qualify::written_relation_name(
                            cat,
                            &fk.parent_table,
                            true,
                            public_hidden_in(ctx),
                        )
                        .map_or_else(
                            || crate::qualify::user_object_name(
                                &fk.parent_table,
                                public_hidden_in(ctx),
                            ),
                            |w| spg_sql::namespace::display_key(&w),
                        ),
                        parent_names.join(", ")
                    );
                    use spg_storage::FkAction;
                    // SPG stores Restrict as the unspecified-action
                    // default (PG's default is NO ACTION, omitted in
                    // its deparse). SPG can't distinguish a declared
                    // RESTRICT from the default → omit both, so the
                    // common case round-trips like PG.
                    let action_word = |a: FkAction| match a {
                        FkAction::Cascade => Some("CASCADE"),
                        FkAction::SetNull => Some("SET NULL"),
                        FkAction::SetDefault => Some("SET DEFAULT"),
                        FkAction::Restrict | FkAction::NoAction => None,
                    };
                    // PG emits ON UPDATE before ON DELETE regardless of
                    // the order they were declared in.
                    if let Some(w) = action_word(fk.on_update) {
                        def.push_str(&alloc::format!(" ON UPDATE {w}"));
                    }
                    if let Some(w) = action_word(fk.on_delete) {
                        def.push_str(&alloc::format!(" ON DELETE {w}"));
                    }
                    return Ok(Value::text(def));
                }
                // CHECK constraints — mirror synth_pg_constraint's PG-style
                // naming (`{t}_{col}_check` / `{t}_check`). PG wraps the
                // predicate in an outer `CHECK (…)`.
                let check_names =
                    crate::system_catalog::pg_check_connames(t, &tname, &t.schema().checks);
                for (ci, pred) in t.schema().checks.iter().enumerate() {
                    if check_names.get(ci).map(String::as_str) != Some(bare) {
                        continue;
                    }
                    let inner = pred.expr.trim();
                    // v7.39 (round 311, V32) — the second argument asks
                    // for PG's PRETTY form, which drops the parentheses
                    // the grammar can put back. The predicate is stored
                    // as text, so it is re-parsed and re-rendered; when
                    // it will not parse the plain text stands, which is
                    // never wrong, only more parenthesised.
                    // v7.39 (round 652) — PG appends NOT VALID to the
                    // deparse of an unvalidated constraint, in both the
                    // plain and the pretty form. That suffix is how
                    // pg_dump reproduces one: dropping it would emit a
                    // constraint the restore then validates, and the
                    // restore of a dump PG itself produced would fail on
                    // the very rows PG grandfathered in.
                    let suffix = if pred.validated { "" } else { " NOT VALID" };
                    // 8.0.3 — in PG's catalog form; see `catalog_deparse`.
                    // 9.0.0 — including the pretty form. It used to come
                    // from `spg_sql::ast::pretty_expr`, a second deparser
                    // that prints the expression as WRITTEN: the pretty
                    // CHECK read `a <> 'q'` where PostgreSQL, which
                    // prints the ANALYZED expression either way, reads
                    // `a <> 'q'::text`. One renderer answers both forms
                    // now, and `pretty` decides only the parentheses.
                    let qualify_in = ctx.catalog.filter(|_| public_hidden_in(ctx));
                    let body = crate::catalog_deparse::predicate_text_in(inner, &t.schema().columns, qualify_in, pretty)
                        .unwrap_or_else(|| {
                            if inner.starts_with('(') && inner.ends_with(')') {
                                inner.to_string()
                            } else {
                                alloc::format!("({inner})")
                            }
                        });
                    return Ok(Value::text(alloc::format!("CHECK ({body}){suffix}")));
                }
                // v7.39 (round 210, EXCLUDE Phase 1) — exclusion constraints.
                // PG deparses `EXCLUDE USING <am> (<col> WITH <op>[, …])`
                // (defaulting the access method to gist when none was named).
                for ex in t.schema().exclusion_constraints.iter() {
                    if ex.name != bare {
                        continue;
                    }
                    let am = ex.method.as_deref().unwrap_or("gist");
                    let elems = ex
                        .elements
                        .iter()
                        .map(|(p, op)| alloc::format!("{} WITH {op}", col_name_at(*p)))
                        .collect::<alloc::vec::Vec<_>>()
                        .join(", ");
                    return Ok(Value::text(alloc::format!("EXCLUDE USING {am} ({elems})")));
                }
                // NOT NULL constraints (PG 18) — `{t}_{col}_not_null` for
                // every NOT NULL column (incl. implicit-from-PK).
                let pk_cols: alloc::collections::BTreeSet<usize> = t
                    .schema()
                    .uniqueness_constraints
                    .iter()
                    .filter(|uc| uc.is_primary_key)
                    .flat_map(|uc| uc.columns.iter().copied())
                    .collect();
                for (i, col) in cols.iter().enumerate() {
                    if col.nullable && !pk_cols.contains(&i) {
                        continue;
                    }
                    if alloc::format!("{tname}_{}_not_null", col.name) == bare {
                        return Ok(Value::text(alloc::format!("NOT NULL {}", col.name)));
                    }
                }
            }
            Ok(Value::Null)
        }
        // v7.37.17 (17.6 siblings) — pg_get_serial_sequence: ORMs
        // (SQLAlchemy, Django, ActiveRecord) call it to detect
        // auto-increment columns.
        "pg_get_serial_sequence" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("pg_get_serial_sequence"), types: arg_type_list(args) });
            }
            let table = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "pg_get_serial_sequence(): table must be text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let col = match &args[1] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "pg_get_serial_sequence(): column must be text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            // 9.0.3 — one implementation, which keeps the schema and
            // answers the sequence the column really owns.
            let Some(cat) = ctx.catalog else {
                return Ok(Value::Null);
            };
            match crate::sequence::serial_sequence_of(cat, &table, &col) {
                Ok(Some(name)) => Ok(Value::text(name)),
                Ok(None) => Ok(Value::Null),
                Err(detail) => Err(EvalError::TypeMismatch { detail }),
            }
        }
        // v7.37.17 (17.6 siblings) — additional pg_catalog probe
        // helpers that ORMs / migration tools emit. All return
        // NULL / empty text where PG would return real DDL text.
        // Full DDL reconstruction queues with the get_ddl surface
        // in v7.40 that reuses spgctl's DDL round-tripper.
        // pg_get_viewdef(view [, pretty]) — REAL: SPG's catalog
        // keeps every view's SQL body; look it up by name (regclass
        // text form; 'public.' qualification stripped). The pretty
        // flag is accepted and ignored — SPG returns the body as
        // written. Numeric-oid input can't map (synthetic oids) →
        // NULL.
        "pg_get_viewdef" => {
            // v7.39 (round 337, V62) — a `::regclass` argument is accepted.
            // It answered NULL, and `::regclass` is the form PG's own
            // documentation and pg_dump use; only the bare name worked.
            // `regclass_name_of` already carries the name through the cast,
            // the way obj_description reads it.
            let Some(cat) = ctx.catalog else {
                return Ok(Value::Null);
            };
            // 7.38.1 S5.1 — the numeric-oid form maps now: pg_class
            // oids are deterministic (relation_name_for_oid is the
            // synths' own reverse), and pg_dump reads views through
            // `pg_get_viewdef(oid)` — a NULL here made every dumped
            // view "appear to be empty".
            // 9.0.2 (C9) — an OID names one relation: take its stored KEY
            // and look the view up by that, exactly. This turned the oid
            // into the name a client reads and searched again, so `sa.tv`
            // answered `public.tv`'s body — and `pg_dump`, which reads
            // every view through this, wrote `CREATE VIEW sa.tv … FROM
            // public.t` (sentori, 9.0.1).
            let oid_arg = match args.first() {
                Some(Value::Int(n)) => Some(i64::from(*n)),
                Some(Value::BigInt(n)) => Some(*n),
                Some(Value::RegClass(oid, _)) => Some(*oid),
                _ => None,
            };
            let name_arg = match oid_arg {
                Some(oid) => crate::system_catalog::relation_key_for_oid(cat, oid),
                None => args.first().and_then(|v| regclass_name_of(v)),
            };
            let Some(name_arg) = name_arg else {
                return Ok(Value::Null);
            };
            // 9.0.1 (C9) — a written name becomes the KEY the registries are
            // keyed by. Stripping only a leading `public.` is the
            // single-schema rule, under which every `sa.x` missed.
            let bare = spg_sql::namespace::key_from_text(&name_arg);
            let bare = bare.as_str();
            let pretty = matches!(args.get(1), Some(Value::Bool(true)));
            // 8.0.3 — names qualified as the session's search path needs.
            let render = |body: &str| {
                pg_viewdef_render_in(body, pretty, public_hidden_in(ctx).then_some(cat), Some(cat))
            };
            if let Some(def) = cat.views_all().get(bare).or_else(|| cat.view(bare)) {
                return Ok(Value::text(render(&def.body)));
            }
            // 7.38.1 S5.1 — materialized views answer too: pg_dump
            // reads BOTH through pg_get_viewdef, and an empty answer
            // made the dumped matview "appear to be empty".
            if let Some(body) = cat.materialized_views().get(bare) {
                return Ok(Value::text(render(body)));
            }
            Ok(Value::Null)
        }
        // v7.38 (read01) — pg_get_expr(adbin, adrelid) deparses a stored node
        // tree to source text. SPG's pg_attrdef.adbin already holds the
        // deparsed default text (SPG has no real pg_node_tree), so the
        // canonical `pg_get_expr(adbin, adrelid) FROM pg_attrdef` form just
        // returns the first argument. A NULL / non-text first arg → NULL.
        "pg_get_expr" => match args.first() {
            // 8.0.3 — with the names in it qualified as the session's search
            // path needs (a serial default's `'t_id_seq'::regclass`, a user
            // function); re-rendered only when one was.
            Some(Value::Text(s)) => {
                if let Some(cat) = ctx.catalog
                    && let Ok(mut e) = spg_sql::parser::parse_expression(s)
                {
                    // 9.0.2 (C9) — a relation in another schema is written
                    // by ITS schema's visibility under every path, not only
                    // under `pg_dump`'s empty one.
                    let changed = if public_hidden_in(ctx) {
                        crate::qualify::qualify_expr(&mut e, cat, &[])
                    } else {
                        crate::qualify::write_regclass_for_path(&mut e, cat)
                    };
                    if changed {
                        return Ok(Value::text(crate::qualify::render_qualified_expr(&e)));
                    }
                }
                Ok(Value::text(s.clone()))
            }
            _ => Ok(Value::Null),
        },
        // v7.39 (round 312, V33) — the function and rule deparses. Both
        // were stubs answering NULL; PG returns a complete, re-runnable
        // statement, which is what reflection tooling and pg_dump read.
        "pg_get_functiondef" => {
            let Some(cat) = ctx.catalog else {
                return Ok(Value::Null);
            };
            // v7.39 (round 339, V63) — `pg_get_functiondef('f'::regproc)`
            // is the spelling PG's docs use.
            // v7.39 (round 342, V65) — and it is now told apart from a
            // bare string: a regproc arrives as its own value, so the
            // TEXT form falls through to the oid path and reports PG's
            // `invalid input syntax for type oid`, as PG does.
            if let Some(Value::RegProc(_, nm)) = args.first() {
                let bare = nm.split_once('(').map_or(nm.as_ref(), |(n, _)| n.trim());
                if let Some(def) = cat.functions().values().find(|f| f.name == bare) {
                    return Ok(Value::text(crate::system_catalog::render_function_def(def)));
                }
            }
            if let Some(Value::Text(nm)) = args.first() {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("invalid input syntax for type oid: \"{nm}\""),
                });
            }
            let Some(oid) = oid_arg(args.first()) else {
                return Ok(Value::Null);
            };
            // Only the oid → name mapping is read here, never an owner.
            let (_, rows) = crate::system_catalog::synth_pg_proc(
                cat,
                &crate::role_directory::RoleDirectory::for_shape_only(),
            );
            // Resolve against the synth view's own oid assignment, the
            // way pg_get_constraintdef does — the forward and reverse
            // directions then cannot drift apart.
            let Some(name) = rows
                .iter()
                .find(|r| matches!(r.values.first(), Some(Value::BigInt(n)) if *n == oid))
                .and_then(|r| r.values.get(1))
                .and_then(|v| match v {
                    Value::Text(s) => Some(s.to_string()),
                    _ => None,
                })
            else {
                return Ok(Value::Null);
            };
            let Some(def) = cat.functions().values().find(|f| f.name == name) else {
                return Ok(Value::Null);
            };
            Ok(Value::text(crate::system_catalog::render_function_def(def)))
        }
        // 8.0.3 — the three pieces `pg_dump` builds a CREATE FUNCTION
        // from, and the SQL-standard body it reads beside them. None
        // existed, so `pg_dump` stopped on the first user function in a
        // database: `function pg_get_function_arguments(bigint) does not
        // exist`. Spelled as `pg_get_functiondef` spells the same parts.
        // PG 18.6 keeps an OUT argument in the identity list (measured);
        // SPG's function surface has no argument defaults to drop.
        "pg_get_function_arguments" | "pg_get_function_identity_arguments" => {
            let (Some(cat), Some(oid)) = (ctx.catalog, oid_arg(args.first())) else {
                return Ok(Value::Null);
            };
            Ok(crate::system_catalog::user_function_for_oid(cat, oid).map_or(Value::Null, |f| {
                Value::text(crate::system_catalog::function_argument_list(f))
            }))
        }
        "pg_get_function_result" => {
            let (Some(cat), Some(oid)) = (ctx.catalog, oid_arg(args.first())) else {
                return Ok(Value::Null);
            };
            Ok(crate::system_catalog::user_function_for_oid(cat, oid).map_or(Value::Null, |f| {
                Value::text(crate::system_catalog::function_result_type(f))
            }))
        }
        // NULL unless the body is `BEGIN ATOMIC`, which SPG does not parse.
        "pg_get_function_sqlbody" => Ok(Value::Null),
        "pg_get_ruledef" => {
            let (Some(cat), Some(oid)) = (ctx.catalog, oid_arg(args.first())) else {
                return Ok(Value::Null);
            };
            let idx = usize::try_from(oid - crate::system_catalog::RULE_OID_BASE).ok();
            let Some(rule) = idx.and_then(|i| cat.rules().get(i)) else {
                return Ok(Value::Null);
            };
            // The pretty spelling drops the schema qualification; that is
            // the only thing the second argument changes here (measured).
            let pretty = matches!(args.get(1), Some(Value::Bool(true)));
            Ok(Value::text(crate::system_catalog::render_rule_def(
                rule,
                !pretty,
                Some(cat),
            )))
        }
        // 8.0.3 — a trigger's definition. It answered NULL, so `pg_dump`
        // wrote a bare `;` where the CREATE TRIGGER belonged and every
        // trigger was lost on restore, silently.
        "pg_get_triggerdef" => {
            let (Some(cat), Some(oid)) = (ctx.catalog, oid_arg(args.first())) else {
                return Ok(Value::Null);
            };
            let qualify = public_hidden_in(ctx);
            Ok(crate::system_catalog::trigger_def(cat, oid, qualify).map_or(Value::Null, Value::text))
        }
        "pg_get_statisticsobjdef" => Ok(Value::Null),
        // 7.38.1 S5.2 — the partition-key deparse: pg_dump composes
        // `PARTITION BY <this>` from it, and NULL printed
        // `PARTITION BY ;` — unrestorable anywhere.
        "pg_get_partkeydef" => {
            let (Some(cat), Some(oid)) = (
                ctx.catalog,
                args.first().and_then(|v| match v {
                    Value::Int(n) => Some(i64::from(*n)),
                    Value::BigInt(n) => Some(*n),
                    Value::RegClass(o, _) => Some(*o),
                    // pg_dump spells it as a quoted literal:
                    // `SELECT pg_get_partkeydef('16388')`.
                    Value::Text(t) => t.trim().parse::<i64>().ok(),
                    _ => None,
                }),
            ) else {
                return Ok(Value::Null);
            };
            Ok(crate::system_catalog::partkey_def_text(cat, oid)
                .map_or(Value::Null, Value::text))
        }
        // pg_get_userbyid always returns "admin" — SPG's single-user
        // model; matches CURRENT_USER default.
        // v7.39 (read01 round 51) — SPG has one login identity per session, so
        // every oid resolves to it (the startup packet's `user`).
        // v7.39 (round 520) — this answered the CURRENT user for every oid,
        // so `pg_get_userbyid(relowner)` named the caller rather than the
        // owner — every row of a catalog join looked self-owned. PG answers
        // the role's name, and `unknown (OID=n)` when the oid names none.
        "pg_get_userbyid" => match args.first() {
            None | Some(Value::Null) => Ok(Value::Null),
            Some(v) => {
                let oid = match v {
                    Value::Int(n) => i64::from(*n),
                    Value::BigInt(n) => *n,
                    _ => return Ok(Value::text(session_user_from_ctx(ctx))),
                };
                Ok(Value::text(
                    ctx.engine
                        .and_then(|e| e.role_name_for_oid(oid))
                        .unwrap_or_else(|| alloc::format!("unknown (OID={oid})")),
                ))
            }
        },
        // pg_size_pretty(bigint) — commonly used by monitoring
        // queries; format a byte count as a human-readable string.
        // For now return empty text so the SELECT succeeds; real
        // formatting queues with a size-utils bump.
        // v7.37.17 (17.6 siblings) — real pg_size_pretty(bigint).
        // Convert byte count into a human-readable string using
        // 1024-boundaries. Matches PG's decision-point table:
        //   [0, 10 KB)     → "N bytes"
        //   [10 KB, 10 MB) → "N kB"
        //   [10 MB, 10 GB) → "N MB"
        //   [10 GB, 10 TB) → "N GB"
        //   [10 TB, ∞)     → "N TB"
        // Rounds to nearest integer at each unit boundary.
        "pg_size_pretty" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("pg_size_pretty"), types: arg_type_list(args) });
            }
            let n: i64 = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::SmallInt(x) => i64::from(*x),
                Value::Int(x) => i64::from(*x),
                Value::BigInt(x) => *x,
                Value::Numeric { scaled, scale, .. } => {
                    let ten_pow = 10i128.pow(*scale as u32);
                    (*scaled / ten_pow) as i64
                }
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "pg_size_pretty(): needs numeric, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let (mut val, mut unit) = (n as f64, "bytes");
            const KB: f64 = 1024.0;
            const CROSSOVER: f64 = 10.0 * KB; // 10 kB threshold
            if val.abs() >= CROSSOVER {
                val /= KB;
                unit = "kB";
                if val.abs() >= CROSSOVER {
                    val /= KB;
                    unit = "MB";
                    if val.abs() >= CROSSOVER {
                        val /= KB;
                        unit = "GB";
                        if val.abs() >= CROSSOVER {
                            val /= KB;
                            unit = "TB";
                            if val.abs() >= CROSSOVER {
                                val /= KB;
                                unit = "PB";
                            }
                        }
                    }
                }
            }
            let s = if unit == "bytes" {
                alloc::format!("{n} bytes")
            } else {
                alloc::format!("{} {unit}", val.round() as i64)
            };
            Ok(Value::text(s))
        }
        // pg_database_size / pg_relation_size / pg_total_relation_size:
        // monitoring dashboards + Postgres exporter emit these.
        // pg_relation_size family — REAL from the storage layer's
        // maintained hot-tier byte meter (Table::hot_bytes, the
        // same counter the freezer budgets against) + the index
        // resident-byte walkers. Cold-tier on-disk accounting joins
        // in v7.38; hot bytes are the live footprint and strictly
        // better than the old constant 0.
        "pg_relation_size"
        | "pg_table_size"
        | "pg_total_relation_size"
        | "pg_indexes_size" => {
            // v7.39 (round 337, V62) — `pg_relation_size('t'::regclass)` is
            // the spelling PG documents, and it answered 0: only bare TEXT
            // was read, so the size of a table anyone asked for the normal
            // way came back as "empty" rather than its bytes.
            let Some(cat) = ctx.catalog else {
                return Ok(Value::BigInt(0));
            };
            // v7.39 (round 519) — the two ends were inverted against PG.
            // Measured: an oid that names NOTHING is NULL there, and a
            // relation with no storage — a view, and every catalog relation
            // SPG synthesises rather than stores — is 0, not NULL. SPG
            // answered 0 for the unknown oid and NULL for the view, which is
            // exactly backwards: a monitoring query summing sizes skipped
            // the rows it should have counted as zero and counted the ones
            // it should have skipped.
            let name_arg = match args.first() {
                None | Some(Value::Null) => return Ok(Value::Null),
                Some(v) => match regclass_name_of(v) {
                    Some(n) => n,
                    // A bare oid: reverse it through the same map regclass
                    // uses. Naming nothing is PG's NULL.
                    None => {
                        let oid = match v {
                            Value::Int(n) => i64::from(*n),
                            Value::BigInt(n) => *n,
                            _ => return Ok(Value::Null),
                        };
                        match crate::system_catalog::relation_name_for_oid(cat, oid) {
                            Some(n) => n,
                            None => return Ok(Value::Null),
                        }
                    }
                },
            };
            // 9.0.1 (C9) — a written name becomes the KEY the registries are
            // keyed by. Stripping only a leading `public.` is the
            // single-schema rule, under which every `sa.x` missed.
            let bare = spg_sql::namespace::key_from_text(&name_arg);
            let bare = bare.as_str();
            let Some(t) = cat.get(bare) else {
                // A relation that exists but stores nothing here — a view,
                // or a synthesised catalog relation — weighs 0. A name that
                // is not a relation at all is NULL.
                //
                // "Synthesised catalog relation" is recognised by its
                // namespace rather than a list: every one SPG answers lives
                // under `pg_` or `information_schema`, and a user table
                // cannot take those names.
                let is_catalog =
                    bare.starts_with("pg_") || bare.starts_with("information_schema");
                return Ok(if cat.has_view(bare) || is_catalog {
                    Value::BigInt(0)
                } else {
                    Value::Null
                });
            };
            let heap = t.hot_bytes() as i64;
            let idx: i64 = t
                .indices()
                .iter()
                .map(|i| i.kind.approx_resident_bytes() as i64)
                .sum();
            Ok(Value::BigInt(match name {
                "pg_relation_size" | "pg_table_size" => heap,
                "pg_indexes_size" => idx,
                _ => heap + idx, // pg_total_relation_size
            }))
        }
        // pg_database_size — the whole hot tier (same meter the
        // SPG_HOT_TIER_BYTES freezer budget reads).
        "pg_database_size" => {
            let Some(cat) = ctx.catalog else {
                return Ok(Value::BigInt(0));
            };
            Ok(Value::BigInt(cat.hot_tier_bytes() as i64))
        }
        // pg_encoding_to_char / pg_char_to_encoding — the encoding
        // lookup pair. SPG always speaks UTF8 (encoding id 6).
        // v7.39 (round 518) — these answered UTF8 and 6 for every input.
        // PG has a table: 0 is SQL_ASCII, 6 is UTF8, 8 is LATIN1, an unknown
        // NUMBER is NULL and an unknown NAME is -1 — the two directions do
        // not fail the same way, which is why both are spelled out.
        "pg_encoding_to_char" => match args.first() {
            Some(Value::Null) | None => Ok(Value::Null),
            Some(v) => {
                let n = match v {
                    Value::Int(n) => i64::from(*n),
                    Value::BigInt(n) => *n,
                    _ => return Ok(Value::Null),
                };
                Ok(PG_ENCODINGS
                    .iter()
                    .find(|(id, _)| i64::from(*id) == n)
                    .map_or(Value::text(String::new()), |(_, name)| {
                        Value::text((*name).to_string())
                    }))
            }
        },
        "pg_char_to_encoding" => match args.first() {
            Some(Value::Null) | None => Ok(Value::Null),
            Some(v) => {
                let name = crate::eval::value_to_text(v);
                Ok(Value::Int(
                    PG_ENCODINGS
                        .iter()
                        .find(|(_, n)| n.eq_ignore_ascii_case(&name))
                        .map_or(-1, |(id, _)| *id),
                ))
            }
        },
        // has_table_privilege / has_column_privilege / has_schema_privilege:
        // permission probes ORMs emit before generating DDL. SPG
        // is single-user, so grant everything.
        // v7.39 (read01 round 51) — has_table_privilege validates like PG
        // before answering: the relation must exist (42P01) and the privilege
        // word must be a real table privilege (22023). SPG's single-role model
        // then always grants it. The other members of the family keep the
        // unconditional `true`.
        "has_table_privilege" => {
            // Forms: (table, priv) | (user, table, priv).
            let (tbl_arg, priv_arg) = match args.len() {
                2 => (&args[0], &args[1]),
                3 => (&args[1], &args[2]),
                n => {
                    return Err(EvalError::WrongArity { name: alloc::string::String::from("has_table_privilege"), types: arg_type_list(args) });
                }
            };
            if matches!(tbl_arg, Value::Null) || matches!(priv_arg, Value::Null) {
                return Ok(Value::Null);
            }
            if let Some(name) = regclass_name_of(tbl_arg)
                && let Some(cat) = ctx.catalog
                && cat.get(&name).is_none()
            {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("relation \"{name}\" does not exist"),
                });
            }
            if let Value::Text(p) = priv_arg {
                // A trailing " WITH GRANT OPTION" is legal on every word.
                let bare = p
                    .as_ref()
                    .trim()
                    .split_once(" WITH ")
                    .map_or(p.as_ref().trim(), |(a, _)| a.trim());
                let known = matches!(
                    bare.to_ascii_uppercase().as_str(),
                    "SELECT"
                        | "INSERT"
                        | "UPDATE"
                        | "DELETE"
                        | "TRUNCATE"
                        | "REFERENCES"
                        | "TRIGGER"
                        | "MAINTAIN"
                );
                if !known {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!("unrecognized privilege type: \"{bare}\""),
                    });
                }
            }
            // v7.39 (read01 round 57) — a REAL answer now: the owner's implicit
            // ALL, plus whatever the table's ACL grants the role (or PUBLIC).
            // The 2-arg form asks about the session's effective role; the 3-arg
            // form names the role. Round 51 answered `true` unconditionally
            // because there were no grants to consult.
            let (Some(name), Some(cat)) = (regclass_name_of(tbl_arg), ctx.catalog) else {
                return Ok(Value::Bool(true));
            };
            let Some(t) = cat.get(&name) else {
                return Ok(Value::Bool(true));
            };
            let Value::Text(p) = priv_arg else {
                return Ok(Value::Bool(true));
            };
            let Some(bit) = crate::acl::priv_from_word(p.as_ref()) else {
                return Ok(Value::Bool(true));
            };
            let role = if args.len() == 3 {
                match &args[0] {
                    Value::Text(r) => alloc::string::String::from(r.as_ref()),
                    _ => current_role_from_ctx(ctx),
                }
            } else {
                current_role_from_ctx(ctx)
            };
            let owner = t
                .schema()
                .owner
                .clone()
                .unwrap_or_else(|| alloc::string::String::from(crate::session::LOGIN_ROLE));
            // v7.39 (read01 round 58) — through role MEMBERSHIP: a grant to a
            // group role answers `true` for its inheriting members. The role
            // set has to come from the engine's user store, which the eval
            // context does not carry, so it rides `ctx.role_set` — filled by
            // `Engine::ev_ctx`. Absent (a bare context) = just the role itself.
            let roles = ctx.users.map_or_else(
                || {
                    let mut s = alloc::collections::BTreeSet::new();
                    s.insert(role.clone());
                    s
                },
                |u| u.effective_roles(&role),
            );
            let held = crate::acl::privs_of_roles(t.schema(), &owner, &roles);
            Ok(Value::Bool(held & bit != 0))
        }
        // v7.39 (read01 round 58) — the COLUMN privilege probes answer from the
        // TABLE's ACL. SPG has no column-level grants (recorded residual), and
        // in PG a column privilege is "the table privilege OR a column-specific
        // grant" — with no column grants, the table privilege IS the answer.
        // Returning an unconditional `true` here (what round 51 did) would be
        // the same lie the round-57 ACL work went and killed: a role that
        // cannot read the table at all would be told it can read the column.
        "has_column_privilege" | "has_any_column_privilege" => {
            // Forms: has_column_privilege([user,] table, column, priv)
            //        has_any_column_privilege([user,] table, priv)
            let is_any = name.eq_ignore_ascii_case("has_any_column_privilege");
            let want = if is_any { 2 } else { 3 };
            let named_role = args.len() == want + 1;
            let base = usize::from(named_role);
            let Some(tbl_arg) = args.get(base) else {
                return Ok(Value::Bool(true));
            };
            let Some(priv_arg) = args.get(base + want - 1) else {
                return Ok(Value::Bool(true));
            };
            if matches!(tbl_arg, Value::Null) || matches!(priv_arg, Value::Null) {
                return Ok(Value::Null);
            }
            let (Some(tname), Some(cat)) = (regclass_name_of(tbl_arg), ctx.catalog) else {
                return Ok(Value::Bool(true));
            };
            let Some(t) = cat.get(&tname) else {
                // v7.39 (round 663) — a synthesised system catalog is not in
                // the user catalog, and treating that as "does not exist"
                // made `has_column_privilege('pg_class'::regclass, 'oid',
                // 'SELECT')` an error where PG answers `t`. PG grants SELECT
                // on the system catalogs to PUBLIC; SPG has no way to revoke
                // it, so the answer is `true` for a read and `false` for the
                // write privileges nobody holds on them.
                if crate::system_catalog::is_synthesised_catalog(&tname, cat) {
                    let Value::Text(p) = priv_arg else {
                        return Ok(Value::Bool(true));
                    };
                    let Some(bit) = crate::acl::priv_from_word(p.as_ref()) else {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "unrecognized privilege type: \"{}\"",
                                p.as_ref()
                            ),
                        });
                    };
                    let select_bit = crate::acl::priv_from_word("SELECT");
                    return Ok(Value::Bool(Some(bit) == select_bit));
                }
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("relation \"{tname}\" does not exist"),
                });
            };
            let Value::Text(p) = priv_arg else {
                return Ok(Value::Bool(true));
            };
            let Some(bit) = crate::acl::priv_from_word(p.as_ref()) else {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("unrecognized privilege type: \"{}\"", p.as_ref()),
                });
            };
            let role = match args.first() {
                Some(Value::Text(r)) if named_role => alloc::string::String::from(r.as_ref()),
                _ => current_role_from_ctx(ctx),
            };
            let owner = t
                .schema()
                .owner
                .clone()
                .unwrap_or_else(|| alloc::string::String::from(crate::session::LOGIN_ROLE));
            let roles = ctx.users.map_or_else(
                || {
                    let mut s = alloc::collections::BTreeSet::new();
                    s.insert(role.clone());
                    s
                },
                |u| u.effective_roles(&role),
            );
            // v7.39 (read01 round 59) — PG's rule: a column privilege is the
            // TABLE's privilege OR the column's own. `has_any_column_privilege`
            // asks whether ANY column carries it.
            let table_held = crate::acl::privs_of_roles(t.schema(), &owner, &roles);
            if table_held & bit != 0 {
                return Ok(Value::Bool(true));
            }
            if is_any {
                return Ok(Value::Bool(
                    t.schema()
                        .columns
                        .iter()
                        .any(|c| crate::acl::column_privs(c, &roles) & bit != 0),
                ));
            }
            let Some(Value::Text(cname)) = args.get(base + 1) else {
                return Ok(Value::Bool(false));
            };
            let Some(col) = t
                .schema()
                .columns
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(cname.as_ref()))
            else {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "column \"{}\" of relation \"{tname}\" does not exist",
                        cname.as_ref()
                    ),
                });
            };
            Ok(Value::Bool(
                crate::acl::column_privs(col, &roles) & bit != 0,
            ))
        }
        // v7.39 (read01 round 58) — `pg_has_role(member, role, 'MEMBER'|'USAGE')`
        // is a REAL membership question now. USAGE asks whether the privileges
        // flow automatically (INHERIT); MEMBER asks whether a `SET ROLE` is
        // possible at all. SPG lets any member SET ROLE, so MEMBER is direct or
        // inherited membership and USAGE is the inheriting kind.
        "pg_has_role" => {
            let (member, role_arg) = match args.len() {
                3 => (
                    match &args[0] {
                        Value::Text(r) => alloc::string::String::from(r.as_ref()),
                        _ => current_role_from_ctx(ctx),
                    },
                    &args[1],
                ),
                2 => (current_role_from_ctx(ctx), &args[0]),
                _ => return Ok(Value::Bool(true)),
            };
            // 9.0.0 — three answers were wrong, all measured on PG 18.6
            // (as the superuser and again after `SET ROLE alice`):
            //
            // | call | superuser | alice |
            // |---|---|---|
            // | `pg_has_role('pg_monitor','USAGE')` | t | f |
            // | `pg_has_role(999999::oid,'USAGE')`  | t | f |
            // | `pg_has_role('no_such','USAGE')`    | ERROR | ERROR |
            //
            // SPG answered `f`, `t`, `f`. The order below is what makes all
            // six agree: a NAME that does not exist raises before anything
            // else, a superuser then holds every role, and only after that
            // does an unresolvable OID answer `false`.
            //
            // Every lookup goes through the ROLE DIRECTORY, which is what
            // `pg_roles` answers from — asking the user store instead said
            // the bootstrap superuser does not exist, because an embedded
            // engine that ran no `CREATE USER` has an empty store while
            // `pg_roles` still lists `admin` and `postgres`. Two surfaces,
            // one question.
            let directory = ctx.engine.map(crate::role_directory::RoleDirectory::of);
            let known = |name: &str| -> bool {
                directory.as_ref().is_some_and(|d| {
                    d.entries().iter().any(|e| e.name.eq_ignore_ascii_case(name))
                }) || ctx.users.is_some_and(|u| u.contains(name))
                    || crate::role_directory::predefined_role(name)
            };
            let by_name: Option<alloc::string::String> = match role_arg {
                Value::Null => return Ok(Value::Null),
                Value::Text(r) => Some(alloc::string::String::from(r.as_ref())),
                _ => None,
            };
            if let Some(role) = &by_name
                && (directory.is_some() || ctx.users.is_some())
                && !known(role)
                && !member.eq_ignore_ascii_case(role)
            {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("role \"{role}\" does not exist"),
                });
            }
            // A SUPERUSER holds every role's privileges. SPG answered `f`, so
            // every one of PostgreSQL's four information_schema views built
            // on this function would have told a superuser it is a member of
            // nothing.
            let member_is_superuser = directory.as_ref().is_some_and(|d| {
                d.entries()
                    .iter()
                    .any(|e| e.name.eq_ignore_ascii_case(&member) && e.superuser)
            }) || ctx
                .users
                .and_then(|u| u.get(&member))
                .is_some_and(|rec| rec.superuser);
            if member_is_superuser {
                return Ok(Value::Bool(true));
            }
            let role = match by_name {
                Some(r) => r,
                None => {
                    // The OID spelling returned `true` for any oid without
                    // looking at it, because a non-`Text` argument fell
                    // straight through.
                    let oid = match role_arg {
                        Value::SmallInt(n) => Some(i64::from(*n)),
                        Value::Int(n) => Some(i64::from(*n)),
                        Value::BigInt(n) => Some(*n),
                        _ => None,
                    };
                    let Some(oid) = oid else {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "pg_has_role() needs a role name or oid, got {}",
                                crate::conversions::pg_type_name_for_error_opt(
                                    role_arg.data_type()
                                )
                            ),
                        });
                    };
                    let Some(d) = directory.as_ref() else {
                        return Ok(Value::Bool(true));
                    };
                    match d.name_of(oid) {
                        // An oid no role carries is `false`, not an error.
                        None => return Ok(Value::Bool(false)),
                        Some(n) => alloc::string::String::from(n),
                    }
                }
            };
            let role = role.as_str();
            if member.eq_ignore_ascii_case(role) {
                return Ok(Value::Bool(true));
            }
            let Some(users) = ctx.users else {
                return Ok(Value::Bool(true));
            };
            Ok(Value::Bool(
                users
                    .effective_roles(&member)
                    .iter()
                    .any(|r| r.eq_ignore_ascii_case(role)),
            ))
        }
        // v7.39 (read01 round 60) — the non-table privilege probes answer from
        // the real ACLs now. PG's defaults are NOT "nobody holds anything":
        // PUBLIC has USAGE on the public schema (but not CREATE — PG 15 revoked
        // that), and CONNECT + TEMPORARY on the database.
        "has_schema_privilege" | "has_database_privilege" | "has_sequence_privilege" => {
            let is_seq = name.eq_ignore_ascii_case("has_sequence_privilege");
            let named_role = args.len() == 3;
            let base = usize::from(named_role);
            let (Some(obj_arg), Some(priv_arg)) = (args.get(base), args.get(base + 1)) else {
                return Ok(Value::Bool(true));
            };
            if matches!(obj_arg, Value::Null) || matches!(priv_arg, Value::Null) {
                return Ok(Value::Null);
            }
            let Value::Text(p) = priv_arg else {
                return Ok(Value::Bool(true));
            };
            let Some(bit) = crate::acl::priv_from_word(p.as_ref()) else {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("unrecognized privilege type: \"{}\"", p.as_ref()),
                });
            };
            let Some(cat) = ctx.catalog else {
                return Ok(Value::Bool(true));
            };
            let role = match args.first() {
                Some(Value::Text(r)) if named_role => alloc::string::String::from(r.as_ref()),
                _ => current_role_from_ctx(ctx),
            };
            let roles = ctx.users.map_or_else(
                || {
                    let mut s = alloc::collections::BTreeSet::new();
                    s.insert(role.clone());
                    s
                },
                |u| u.effective_roles(&role),
            );
            let held = if is_seq {
                let Some(sname) = regclass_name_of(obj_arg) else {
                    return Ok(Value::Bool(true));
                };
                let Some(seq) = cat.sequence(&sname) else {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!("relation \"{sname}\" does not exist"),
                    });
                };
                let owner = seq
                    .owner
                    .as_deref()
                    .unwrap_or(crate::session::LOGIN_ROLE);
                if roles.iter().any(|r| r.eq_ignore_ascii_case(owner)) {
                    spg_storage::priv_bits::ALL_SEQUENCE
                } else {
                    let mut h = 0;
                    for a in &seq.acl {
                        if a.grantee.is_empty()
                            || roles.iter().any(|r| a.grantee.eq_ignore_ascii_case(r))
                        {
                            h |= a.privs;
                        }
                    }
                    h
                }
            } else {
                crate::acl::catalog_object_privs(
                    cat,
                    name.eq_ignore_ascii_case("has_schema_privilege"),
                    &roles,
                )
            };
            Ok(Value::Bool(held & bit != 0))
        }
        // v7.39 (read01 round 61) — EXECUTE, for real. The default is `true`
        // because PG grants it to PUBLIC, not because we are guessing.
        "has_function_privilege" => {
            let named_role = args.len() == 3;
            let base = usize::from(named_role);
            let (Some(fn_arg), Some(priv_arg)) = (args.get(base), args.get(base + 1)) else {
                return Ok(Value::Bool(true));
            };
            if matches!(fn_arg, Value::Null) || matches!(priv_arg, Value::Null) {
                return Ok(Value::Null);
            }
            let Value::Text(fname) = fn_arg else {
                return Ok(Value::Bool(true));
            };
            // PG names a function as `f1(int)` — the signature picks the
            // overload. Without one, the name has to be unambiguous.
            let text = fname.as_ref().trim();
            let (bare, sig) = match text.split_once('(') {
                Some((n, rest)) => (n.trim(), Some(rest.trim_end_matches(')'))),
                None => (text, None),
            };
            let Some(cat) = ctx.catalog else {
                return Ok(Value::Bool(true));
            };
            let def = match sig {
                Some(types) => {
                    let key = spg_storage::function_signature_key(
                        bare,
                        &alloc::format!("({types})"),
                    );
                    cat.function_by_key(&key)
                }
                None => {
                    let all = cat.functions_named(bare);
                    if all.len() == 1 { Some(all[0]) } else { None }
                }
            };
            let Some(def) = def else {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("function {} does not exist", fname.as_ref()),
                });
            };
            let role = match args.first() {
                Some(Value::Text(r)) if named_role => alloc::string::String::from(r.as_ref()),
                _ => current_role_from_ctx(ctx),
            };
            let roles = ctx.users.map_or_else(
                || {
                    let mut s = alloc::collections::BTreeSet::new();
                    s.insert(role.clone());
                    s
                },
                |u| u.effective_roles(&role),
            );
            let Value::Text(p) = priv_arg else {
                return Ok(Value::Bool(true));
            };
            let Some(bit) = crate::acl::priv_from_word(p.as_ref()) else {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("unrecognized privilege type: \"{}\"", p.as_ref()),
                });
            };
            Ok(Value::Bool(
                crate::acl::function_privs(def, &roles) & bit != 0,
            ))
        }
        "has_language_privilege"
        | "has_tablespace_privilege"
        | "has_type_privilege"
        // v7.37.17 (17.6 siblings) — round out the privilege
        // family. `has_any_column_privilege(obj, priv)` is a
        // sibling of has_column_privilege used by ORMs to detect
        // "can the current role touch this table at all?".
        // `has_server_privilege` / `has_foreign_data_wrapper_privilege`
        // are for foreign-data callers; SPG has no FDW yet so
        // return true. `has_parameter_privilege` (PG 15+) probes
        // ALTER SYSTEM permission on a GUC. `pg_has_role` is the
        // role-membership check used by RBAC-aware tooling.
        | "has_server_privilege"
        | "has_foreign_data_wrapper_privilege"
        | "has_parameter_privilege" => Ok(Value::Bool(true)),
        // v7.39 (read01 pgstatfuncs.c) — pg_backend_pid reports the REAL
        // calling-connection id (the same value pg_stat_activity.pid and
        // BackendKeyData carry), via the host slot; embedded runs → 1.
        "pg_backend_pid" => Ok(Value::Int(
            ctx.backend_pid_fn
                .map_or(1, |f| i32::try_from(f()).unwrap_or(i32::MAX)),
        )),
        // v7.37.17 (17.6 siblings) — PG 16+ system_user() returns
        // the authenticated identity in "auth_method:user_name"
        // form (e.g. "cert:alice", "scram-sha-256:bob"). SPG has
        // no wire-level auth surface yet; return a stable
        // "trust:admin" placeholder so callers get a non-NULL
        // formatted value.
        // v7.39 (read01 round 51) — follows the login identity now.
        "system_user" => Ok(Value::text(alloc::format!(
            "trust:{}",
            session_user_from_ctx(ctx)
        ))),
        // current_query() / pg_stat_get_backend_activity — the SQL
        // string of the currently-executing query. SPG doesn't
        // expose the executing text back to itself; return empty
        // text. pg_dump/pg_dumpall probe this for lockcheck info.
        "current_query" | "pg_current_query" => {
            Ok(Value::text::<String>(String::new()))
        }
        // pg_column_summary — pg_stats-family helper. Return NULL
        // until real per-column stats land with the statistics epic.
        "pg_column_summary" => Ok(Value::Null),
        // pg_conf_load_time / pg_postmaster_start_time — return
        // process start time in the embedded case; wire-layer has
        // real timestamps.
        // v7.37.17 (17.6 siblings) — return a fixed 2020-01-01 UTC
        // timestamp so monitoring exporters that emit these get a
        // valid timestamp (real per-session/per-cluster start time
        // threads with v7.38 wall-clock plumbing).
        "pg_conf_load_time"
        | "pg_postmaster_start_time"
        | "pg_backend_start_time"
        | "pg_stat_get_backend_start" => {
            const ANCHOR_2020_UTC: i64 = 1_577_836_800_000_000;
            Ok(Value::Timestamp(ANCHOR_2020_UTC))
        }
        // pg_stat_get_backend_activity/state/wait_event etc. —
        // per-backend probes. Return NULL until v7.38 backend
        // tracking.
        "pg_stat_get_backend_activity_start"
        | "pg_stat_get_backend_client_addr"
        | "pg_stat_get_backend_client_port"
        | "pg_stat_get_backend_dbid"
        | "pg_stat_get_backend_pid"
        | "pg_stat_get_backend_userid"
        | "pg_stat_get_backend_wait_event"
        | "pg_stat_get_backend_wait_event_type"
        | "pg_stat_get_backend_xact_start"
        | "pg_stat_get_backend_subxact"
        | "pg_stat_get_backend_idset" => Ok(Value::Null),
        // pg_notify(channel, payload) — LISTEN/NOTIFY delivery.
        // SPG has no async notification channel yet; accept + return
        // void (NULL).
        "pg_notify" => Ok(Value::Void),
        // information_schema._pg_* internal helpers — SQLAlchemy,
        // asyncpg and JDBC's DatabaseMetaData introspection queries
        // call these. The typmod math is real (PG's atttypmod
        // encoding: varchar/bpchar typmod = len + 4; numeric
        // typmod = ((precision << 16) | scale) + 4).
        "_pg_char_max_length" | "_pg_char_octet_length" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let int_of = |v: &Value<'_>| -> Option<i64> {
                match v {
                    Value::Int(n) => Some(i64::from(*n)),
                    Value::BigInt(n) => Some(*n),
                    Value::SmallInt(n) => Some(i64::from(*n)),
                    _ => None,
                }
            };
            match (int_of(&args[0]), int_of(&args[1])) {
                (Some(typid), Some(typmod)) => {
                    // 1043 varchar, 1042 bpchar.
                    if (typid == 1043 || typid == 1042) && typmod >= 4 {
                        let len = typmod - 4;
                        if name == "_pg_char_octet_length" {
                            // Worst-case UTF-8 expansion, like PG.
                            Ok(Value::Int((len * 4) as i32))
                        } else {
                            Ok(Value::Int(len as i32))
                        }
                    } else {
                        Ok(Value::Null)
                    }
                }
                _ => Ok(Value::Null),
            }
        }
        "_pg_numeric_precision" | "_pg_numeric_scale" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let int_of = |v: &Value<'_>| -> Option<i64> {
                match v {
                    Value::Int(n) => Some(i64::from(*n)),
                    Value::BigInt(n) => Some(*n),
                    Value::SmallInt(n) => Some(i64::from(*n)),
                    _ => None,
                }
            };
            match (int_of(&args[0]), int_of(&args[1])) {
                (Some(typid), Some(typmod)) => match typid {
                    // Fixed-precision integer types.
                    21 if name == "_pg_numeric_precision" => Ok(Value::Int(16)),
                    23 if name == "_pg_numeric_precision" => Ok(Value::Int(32)),
                    20 if name == "_pg_numeric_precision" => Ok(Value::Int(64)),
                    21 | 23 | 20 => Ok(Value::Int(0)),
                    // 1700 numeric: typmod packs (precision, scale).
                    1700 if typmod >= 4 => {
                        let packed = typmod - 4;
                        if name == "_pg_numeric_precision" {
                            Ok(Value::Int(((packed >> 16) & 0xFFFF) as i32))
                        } else {
                            Ok(Value::Int((packed & 0xFFFF) as i32))
                        }
                    }
                    _ => Ok(Value::Null),
                },
                _ => Ok(Value::Null),
            }
        }
        "_pg_datetime_precision" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let int_of = |v: &Value<'_>| -> Option<i64> {
                match v {
                    Value::Int(n) => Some(i64::from(*n)),
                    Value::BigInt(n) => Some(*n),
                    Value::SmallInt(n) => Some(i64::from(*n)),
                    _ => None,
                }
            };
            match (int_of(&args[0]), int_of(&args[1])) {
                (Some(typid), Some(typmod)) => match typid {
                    // 1082 date has no fractional seconds.
                    1082 => Ok(Value::Int(0)),
                    // time/timestamp family: default precision 6,
                    // explicit typmod overrides.
                    1083 | 1114 | 1184 | 1266 => {
                        if typmod < 0 {
                            Ok(Value::Int(6))
                        } else {
                            Ok(Value::Int(typmod as i32))
                        }
                    }
                    _ => Ok(Value::Null),
                },
                _ => Ok(Value::Null),
            }
        }
        // Record-consuming internals — _pg_expandarray is an SRF
        // (SQLAlchemy walks index columns through it); truetypid /
        // truetypmod take pg_attribute+pg_type records. NULL keeps
        // the introspection queries parseable.
        "_pg_expandarray"
        | "_pg_index_position"
        | "_pg_truetypid"
        | "_pg_truetypmod"
        | "_pg_interval_type" => Ok(Value::Null),
        // Updatability probes — information_schema.views'
        // is_updatable/is_insertable_into and psql \d+ both test
        // pg_relation_is_updatable's event bitmask (8=INSERT,
        // 4=UPDATE, 16=DELETE → 28 = fully updatable). SPG tables
        // are always updatable; views are too (the v7.37.19 auto-
        // updatable redirect handles INSERT/UPDATE/DELETE);
        // missing relation → 0.
        "pg_relation_is_updatable" => {
            let bare_owned;
            // v7.39 (round 337, V62) — read the `::regclass` spelling too;
            // PG's own signature is `pg_relation_is_updatable(regclass, bool)`.
            let bare: &str = match args.first() {
                None | Some(Value::Null) => return Ok(Value::Null),
                Some(v) => match regclass_name_of(v) {
                    Some(n) => {
                        // 9.0.1 (C9) — the KEY, so `sa.v` is reached.
                        bare_owned = spg_sql::namespace::key_from_text(&n);
                        &bare_owned
                    }
                    // Numeric oid input — assume a known relation
                    // (synthetic oids have no reverse map).
                    None => return Ok(Value::Int(28)),
                },
            };
            let Some(cat) = ctx.catalog else {
                return Ok(Value::Int(0));
            };
            let known = cat.get(bare).is_some()
                || cat.has_view(bare);
            Ok(Value::Int(if known { 28 } else { 0 }))
        }
        // pg_column_is_updatable(rel, attnum, include_triggers) —
        // per-column form; SPG has no generated/identity columns
        // blocking updates, so it mirrors the relation answer.
        "pg_column_is_updatable" => {
            let bare_owned;
            let bare: &str = match args.first() {
                None | Some(Value::Null) => return Ok(Value::Null),
                Some(Value::Text(s)) => {
                    // 9.0.1 (C9) — the KEY, so `sa.v` is reached.
                    bare_owned = spg_sql::namespace::key_from_text(s);
                    &bare_owned
                }
                Some(_) => return Ok(Value::Bool(true)),
            };
            let Some(cat) = ctx.catalog else {
                return Ok(Value::Bool(false));
            };
            let known = cat.get(bare).is_some()
                || cat.has_view(bare);
            Ok(Value::Bool(known))
        }
        // row_security_active(rel) — SPG has no row-level security.
        "row_security_active" => match args.first() {
            None | Some(Value::Null) => Ok(Value::Null),
            _ => Ok(Value::Bool(false)),
        },
        // getdatabaseencoding() — SPG is UTF-8-only, like
        // pg_client_encoding / pg_encoding_to_char.
        "getdatabaseencoding" => Ok(Value::text::<String>("UTF8".into())),
        // current_schemas(include_implicit) — the effective search
        // path. SPG is single-schema 'public'; with the implicit
        // flag PG prepends pg_catalog.
        "current_schemas" => {
            let include_implicit = match args.first() {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(other) => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "current_schemas() takes a BOOL, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            // 8.0.3 — the path the session SET, its existing schemas only,
            // as `current_schema` already reads it. It answered `{public}`
            // whatever the path was, and `pg_dump` copies this array into
            // its output's `set_config('search_path', …)`.
            let path = ctx
                .session_gucs
                .and_then(|g| g.get("search_path"))
                .map_or("\"$user\", public", String::as_str);
            let me = session_user_from_ctx(ctx);
            let mut schemas: alloc::vec::Vec<Option<alloc::string::String>> =
                alloc::vec::Vec::new();
            if include_implicit {
                schemas.push(Some("pg_catalog".into()));
            }
            for raw in path.split(',') {
                let name = raw.trim().trim_matches('"');
                let name = if name == "$user" { me.as_str() } else { name };
                if name.is_empty() || (include_implicit && name == "pg_catalog") {
                    continue;
                }
                if ctx.catalog.is_none_or(|cat| cat.schema_exists(name)) {
                    schemas.push(Some(alloc::string::String::from(name)));
                }
            }
            Ok(Value::TextArray(schemas))
        }
        // pg_trigger_depth() — nesting level of trigger execution.
        // SPG's trigger surface doesn't re-enter; top level = 0.
        "pg_trigger_depth" => Ok(Value::Int(0)),
        // pg_jit_available() — SPG has no LLVM JIT.
        "pg_jit_available" => Ok(Value::Bool(false)),
        // pg_listening_channels() — LISTEN registrations (SRF).
        // Scalar surface: NULL (no channels).
        "pg_listening_channels" => Ok(Value::Null),
        // Event-trigger context readers — only meaningful inside a running
        // event trigger.
        //
        // v7.39 (round 637) — they used to answer NULL "to stay
        // parse-through for tooling", which the comment said outright while
        // noting PG errors. A tool reading NULL concludes there were no DDL
        // commands; PG tells it the question cannot be asked here. Each
        // message names the trigger kind it needs, measured from PG18.
        "pg_event_trigger_ddl_commands" => Err(EvalError::TypeMismatch {
            detail: "pg_event_trigger_ddl_commands() can only be called in an event trigger function"
                .into(),
        }),
        "pg_event_trigger_dropped_objects" => Err(EvalError::TypeMismatch {
            detail: "pg_event_trigger_dropped_objects() can only be called in a sql_drop event trigger function"
                .into(),
        }),
        "pg_event_trigger_table_rewrite_oid" => Err(EvalError::TypeMismatch {
            detail: "pg_event_trigger_table_rewrite_oid() can only be called in a table_rewrite event trigger function"
                .into(),
        }),
        "pg_event_trigger_table_rewrite_reason" => Err(EvalError::TypeMismatch {
            detail: "pg_event_trigger_table_rewrite_reason() can only be called in a table_rewrite event trigger function"
                .into(),
        }),
        // v7.39 (round 318, V51) — pg_cancel_backend / pg_terminate_backend
        // really signal the named connection through the host's registry.
        // They used to return `true` unconditionally WITHOUT doing anything,
        // so an operator (or a supervisor script) was told a runaway
        // connection had been cancelled while it kept running.
        //
        // PG 18.4 measured: an id that is not a live backend answers `f`
        // with `WARNING: PID N is not a PostgreSQL backend process`; the
        // host raises that warning, since it is the side that knows.
        // Cancel stops the target's current statement; terminate also
        // closes it. Signalling yourself is legal and hits you.
        "pg_cancel_backend" | "pg_terminate_backend" => {
            let pid = match args.first() {
                Some(Value::Int(n)) => i64::from(*n),
                Some(Value::BigInt(n)) => *n,
                Some(Value::SmallInt(n)) => i64::from(*n),
                _ => return Ok(Value::Null),
            };
            let Ok(pid) = u32::try_from(pid) else {
                return Ok(Value::Bool(false));
            };
            let terminate = name == "pg_terminate_backend";
            Ok(Value::Bool(
                ctx.backend_signal_fn.is_some_and(|f| f(pid, terminate)),
            ))
        }
        // v7.37.17 (17.6 siblings) — string / catalog helpers.
        // quote_ident wraps a bare identifier in "…" if it needs
        // quoting; quote_literal / quote_nullable wrap string values
        // in '…' (or NULL for null). Basic implementations that
        // don't check the identifier-safe character class — always
        // quote to be safe.
        "quote_ident" => match args.first() {
            Some(Value::Text(s)) => Ok(Value::text(pg_quote_ident(s))),
            Some(Value::Null) | None => Ok(Value::Null),
            Some(other) => Ok(Value::text(pg_quote_ident(&value_to_format_text(other)))),
        },
        // quote_literal / quote_nullable are the anyelement→text cast
        // followed by literal-quoting, so non-text values render as PG's
        // `::text` cast would (bool → true/false, not the t/f wire form;
        // numbers/date/timestamp via the canonical renderer) rather than
        // leaking a Rust debug dump. pg_quote_literal handles the E'…'
        // backslash-escape form for both.
        "quote_literal" => match args.first() {
            Some(Value::Null) | None => Ok(Value::Null),
            Some(Value::Text(s)) => Ok(Value::text(pg_quote_literal(s))),
            Some(Value::Bool(b)) => {
                Ok(Value::text(pg_quote_literal(if *b { "true" } else { "false" })))
            }
            Some(other) => Ok(Value::text(pg_quote_literal(&value_to_format_text(other)))),
        },
        "quote_nullable" => match args.first() {
            None | Some(Value::Null) => Ok(Value::text::<String>("NULL".into())),
            Some(Value::Text(s)) => Ok(Value::text(pg_quote_literal(s))),
            Some(Value::Bool(b)) => {
                Ok(Value::text(pg_quote_literal(if *b { "true" } else { "false" })))
            }
            Some(other) => Ok(Value::text(pg_quote_literal(&value_to_format_text(other)))),
        },
        // format_type(type_oid [, typmod]) — REAL: canonical SQL
        // display names for the pg_type oid map SPG ships, with
        // PG's typmod rendering (varchar(n), numeric(p,s),
        // timestamp(n)). Unknown oid → PG returns "???"; SPG
        // matches. NULL oid → NULL.
        "format_type" => {
            // An `_`-prefixed internal name (`_int4`, `_text`) is an array
            // type: render the element spelling followed by `[]` (PG:
            // `integer[]`, `text[]`).
            let mut is_array = false;
            let oid = match args.first() {
                None | Some(Value::Null) => return Ok(Value::Null),
                Some(Value::Int(n)) => i64::from(*n),
                Some(Value::BigInt(n)) => *n,
                Some(Value::SmallInt(n)) => i64::from(*n),
                // v7.39 (round 648) — a regtype carries its oid now, so
                // there is nothing to look up. The comment here used to
                // say SPG's `::regtype` yields the type NAME because it
                // has no OID space; it has one.
                Some(Value::RegType(oid, _)) => *oid,
                // A bare name still arrives as Text — `format_type` takes
                // one from a catalog column as readily as from a cast.
                // Map the internal / SQL spelling back to an OID and reuse
                // the OID path (which also renders the typmod).
                Some(Value::Text(s)) => {
                    let raw = s.trim().trim_start_matches("pg_catalog.").to_ascii_lowercase();
                    let name = match raw.strip_prefix('_') {
                        Some(elem) => {
                            is_array = true;
                            alloc::string::String::from(elem)
                        }
                        None => raw,
                    };
                    match name.as_str() {
                        "bool" | "boolean" => 16,
                        "bytea" => 17,
                        "\"char\"" | "char" => 18,
                        "name" => 19,
                        "int8" | "bigint" => 20,
                        "int2" | "smallint" => 21,
                        "int4" | "integer" | "int" => 23,
                        "text" => 25,
                        "oid" => 26,
                        "json" => 114,
                        "xml" => 142,
                        "float4" | "real" => 700,
                        "float8" | "double precision" => 701,
                        "cidr" => 650,
                        "inet" => 869,
                        "macaddr" => 829,
                        "macaddr8" => 774,
                        "money" => 790,
                        "bpchar" | "character" => 1042,
                        "varchar" | "character varying" => 1043,
                        "date" => 1082,
                        "time" | "time without time zone" => 1083,
                        "timestamp" | "timestamp without time zone" => 1114,
                        "timestamptz" | "timestamp with time zone" => 1184,
                        "interval" => 1186,
                        "timetz" | "time with time zone" => 1266,
                        "bit" => 1560,
                        "varbit" | "bit varying" => 1562,
                        "numeric" | "decimal" => 1700,
                        "uuid" => 2950,
                        "jsonb" => 3802,
                        "tsvector" => 3614,
                        "tsquery" => 3615,
                        "int4range" => 3904,
                        "numrange" => 3906,
                        "tsrange" => 3908,
                        "tstzrange" => 3910,
                        "daterange" => 3912,
                        "int8range" => 3926,
                        _ => {
                            return Ok(Value::text(if is_array {
                                alloc::format!("{name}[]")
                            } else {
                                name
                            }));
                        }
                    }
                }
                Some(_) => return Ok(Value::Null),
            };
            let typmod_given = matches!(
                args.get(1),
                Some(Value::Int(_) | Value::BigInt(_) | Value::SmallInt(_))
            );
            let typmod = match args.get(1) {
                Some(Value::Int(n)) => i64::from(*n),
                Some(Value::BigInt(n)) => *n,
                Some(Value::SmallInt(n)) => i64::from(*n),
                _ => -1,
            };
            // A standard array-type OID renders as `<element>[]` (PG's
            // typelem deconstruction).
            let oid = match crate::conversions::array_oid_element(oid) {
                Some(elem) => {
                    is_array = true;
                    elem
                }
                None => oid,
            };
            // PG's typmod-GIVEN-but--1 specials: bpchar/-1 is NOT the same
            // as CHARACTER (which means CHARACTER(1)), so PG reports the
            // internal name; same for bit (quoted — it's a keyword).
            if typmod_given && typmod < 0 {
                if oid == 1042 {
                    let n = if is_array { "bpchar[]" } else { "bpchar" };
                    return Ok(Value::text::<String>(n.into()));
                }
                if oid == 1560 {
                    let n = if is_array { "\"bit\"[]" } else { "\"bit\"" };
                    return Ok(Value::text::<String>(n.into()));
                }
            }
            // PG's deparse names (SQL-standard spellings, not the
            // internal typname) — shared with the `::regtype` cast.
            // v7.39 (round 621) — a user-defined type is named by its own
            // name. Round 621 put enums, composites and domains into
            // `pg_type`; this reader had to learn them too, or
            // `format_type(t.oid, -1)` over `pg_type` answered `???` for a row
            // `pg_type` had just started returning. Owned, not leaked: this
            // runs once per row of whatever is being described.
            // 9.0.0 — `_owned` resolves the ARRAY oids too, through
            // `ARRAY_TYPE_OIDS`. The scalar-only lookup made
            // `format_type(1008, -1)` answer `???` where PostgreSQL 18.6
            // says `regproc[]`.
            let Some(base) = crate::conversions::regtype_oid_to_name_owned(oid)
                .or_else(|| {
                    ctx.catalog.and_then(|cat| {
                        let (e, c, d) = crate::system_catalog::user_type_oids(cat);
                        e.into_iter()
                            .chain(c)
                            .chain(d)
                            .find(|(_, o)| *o == oid)
                            // 8.0.3 — qualified when the search path
                            // would not find it bare; see `qualify`.
                            .map(|(n, _)| {
                                crate::qualify::user_object_name(&n, public_hidden_in(ctx))
                            })
                    })
                })
            else {
                return Ok(Value::text::<String>("???".into()));
            };
            let rendered = if typmod >= 0 && matches!(oid, 1560 | 1562) {
                // bit typmods are the bit count directly (no varlena
                // header offset).
                alloc::format!("{base}({typmod})")
            } else if typmod >= 4 {
                match oid {
                    1042 | 1043 => {
                        alloc::format!("{base}({})", typmod - 4)
                    }
                    1700 => {
                        let packed = typmod - 4;
                        alloc::format!(
                            "{base}({},{})",
                            (packed >> 16) & 0xFFFF,
                            packed & 0xFFFF
                        )
                    }
                    _ => base.clone(),
                }
            } else if typmod >= 0
                && matches!(oid, 1083 | 1114 | 1184 | 1266)
            {
                // time/timestamp precision: 'timestamp(3) without
                // time zone' — the precision goes before the tz
                // qualifier.
                match base.split_once(' ') {
                    Some((head, tail)) => {
                        alloc::format!("{head}({typmod}) {tail}")
                    }
                    None => alloc::format!("{base}({typmod})"),
                }
            } else {
                base
            };
            Ok(Value::text(if is_array {
                alloc::format!("{rendered}[]")
            } else {
                rendered
            }))
        }
        // v7.39 (read01 round 50) — obj_description / col_description read the
        // catalog's COMMENT store (COMMENT ON used to be swallowed as dump
        // noise, so these always returned NULL). The object is named by a
        // regclass value, which carries its name. shobj_description covers
        // shared objects (databases / roles) — SPG has no per-database comment
        // store, so it stays NULL.
        "obj_description" => {
            let Some(cat) = ctx.catalog else {
                return Ok(Value::Null);
            };
            // v7.39 (round 636) — same class: a zero-arg call panicked here.
            let Some(first) = args.first() else {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("obj_description"), types: arg_type_list(args) });
            };
            // 8.0.3 — an object that is not a relation, named by oid and
            // catalog (`obj_description(2200, 'pg_namespace')`), answers from
            // `pg_description`, where schema, function, type and extension
            // comments live. Only relations were looked up, by name.
            if let (Some(oid), Some(Value::Text(class))) = (oid_arg(Some(first)), args.get(1))
                && !class.eq_ignore_ascii_case("pg_class")
                && let Some(classoid) = crate::eval::regclass_name_to_oid(cat, class)
            {
                let (_, rows) = crate::system_catalog::synth_pg_description(cat);
                let found = rows.iter().find(|r| {
                    matches!((&r.values[0], &r.values[1]),
                        (Value::Int(o), Value::Int(c)) if i64::from(*o) == oid && i64::from(*c) == classoid)
                });
                return Ok(found.map_or(Value::Null, |r| r.values[3].clone()));
            }
            // 9.0.2 (C9) — a relation's comment is read by its OID, from
            // `pg_description`, which already maps each stored comment to
            // the relation it names. Probing the comment store by the NAME
            // a regclass carries found nothing for a relation in a schema
            // (the store is keyed by the relation's key, and the name is
            // `sw.t`) — `obj_description('sw.t'::regclass)` was NULL.
            let Some(oid) = relation_oid_of_arg(cat, first) else {
                return Ok(Value::Null);
            };
            Ok(description_of(cat, oid, 1259, 0))
        }
        "col_description" => {
            let Some(cat) = ctx.catalog else {
                return Ok(Value::Null);
            };
            if args.len() != 2 {
                return Ok(Value::Null);
            }
            // 9.0.2 (C9) — by OID, from `pg_description`; see
            // `obj_description`.
            let Some(oid) = relation_oid_of_arg(cat, &args[0]) else {
                return Ok(Value::Null);
            };
            let attnum = match &args[1] {
                Value::SmallInt(n) => i64::from(*n),
                Value::Int(n) => i64::from(*n),
                Value::BigInt(n) => *n,
                _ => return Ok(Value::Null),
            };
            let Ok(subid) = i32::try_from(attnum) else {
                return Ok(Value::Null);
            };
            Ok(description_of(cat, oid, 1259, subid))
        }
        "shobj_description" => Ok(Value::Null),
        // acldefault(objtype, owner_oid) — the ACL an object of that
        // type has when nobody has granted anything, in PG's text form.
        // Every privilege string below is a PG18 reading, and the
        // owner's name comes from the oid, as `pg_get_userbyid` does.
        "acldefault" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("acldefault"), types: arg_type_list(args) });
            }
            // v7.39 (round 522) — this REJECTED the type it documents.
            // PG declares the parameter `"char"`, so `acldefault('r'::"char",
            // 10)` is the canonical call and the only one psql's own
            // introspection makes; SPG accepted TEXT and errored on a
            // Char1 with "objtype must be \"char\"", which is what it had
            // just been handed.
            let objtype = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.as_ref().to_string(),
                Value::Char1(c) => alloc::string::String::from(char::from(*c)),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "acldefault() objtype must be \"char\", got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let owner_oid = match &args[1] {
                Value::Null => return Ok(Value::Null),
                Value::Int(n) => i64::from(*n),
                Value::BigInt(n) => *n,
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "acldefault() owner must be an oid, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            // Measured against PG18 for every object type it accepts.
            // Two readings the old table had wrong: `L` is a LARGE
            // OBJECT (`rw`), not a language — the language code is
            // lowercase `l` — and a relation carries `m` (MAINTAIN),
            // which PG 17 added and nothing here had.
            //
            // The second element is what PUBLIC gets by default, and
            // four types grant it something. Dropping it made
            // `acldefault('f', …)` claim an EXECUTE-restricted function
            // where PG grants execute to the world.
            let (owner_privs, public_privs) = match objtype.as_str() {
                "r" => ("arwdDxtm", ""),
                "s" => ("rwU", ""),
                "f" => ("X", "X"),
                "d" => ("CTc", "Tc"),
                "n" => ("UC", ""),
                "l" => ("U", "U"),
                "L" => ("rw", ""),
                "t" => ("C", ""),
                "T" => ("U", "U"),
                "F" => ("U", ""),
                "S" => ("U", ""),
                "p" => ("sA", ""),
                // A column's default is genuinely empty — it inherits
                // whatever the table grants.
                "c" => ("", ""),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "acldefault(): unrecognized object type {other:?}"
                        ),
                    });
                }
            };
            if owner_privs.is_empty() {
                return Ok(Value::TextArray(alloc::vec![]));
            }
            // An oid that names no role renders as the NUMBER, both as
            // grantee and as grantor (measured: `acldefault('r', 999)`
            // → `{999=arwdDxtm/999}`). The old arm ignored the argument
            // and said `admin` whoever was asked about.
            let owner = ctx
                .engine
                .and_then(|e| e.role_name_for_oid(owner_oid))
                .unwrap_or_else(|| alloc::format!("{owner_oid}"));
            let mut items = alloc::vec![];
            if !public_privs.is_empty() {
                // PUBLIC is the empty name before the `=`, and it comes
                // first.
                items.push(Some(alloc::format!("={public_privs}/{owner}")));
            }
            items.push(Some(alloc::format!("{owner}={owner_privs}/{owner}")));
            Ok(Value::TextArray(items))
        }
        // makeaclitem(grantee_oid, grantor_oid, privileges, grantable)
        // — construct one aclitem in PG's text form. Grantee oid 0 =
        // PUBLIC (empty name before '='); '*' suffix per privilege
        // when grantable. SPG's single-role model names every
        // non-zero oid 'admin'.
        "makeaclitem" => {
            if args.len() != 4 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("makeaclitem"), types: arg_type_list(args) });
            }
            if args.iter().any(|v| matches!(v, Value::Null)) {
                return Ok(Value::Null);
            }
            let grantee_is_public = match &args[0] {
                Value::Int(n) => *n == 0,
                Value::BigInt(n) => *n == 0,
                Value::SmallInt(n) => *n == 0,
                _ => false,
            };
            let privileges = match &args[2] {
                Value::Text(s) => s.as_ref().to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "makeaclitem() privileges must be text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let grantable = matches!(&args[3], Value::Bool(true));
            let mut letters = alloc::string::String::new();
            for piece in privileges.split(',') {
                let letter = match piece.trim().to_ascii_uppercase().as_str() {
                    "SELECT" => 'r',
                    "INSERT" => 'a',
                    "UPDATE" => 'w',
                    "DELETE" => 'd',
                    "TRUNCATE" => 'D',
                    "REFERENCES" => 'x',
                    "TRIGGER" => 't',
                    "EXECUTE" => 'X',
                    "USAGE" => 'U',
                    "CREATE" => 'C',
                    "CONNECT" => 'c',
                    "TEMPORARY" | "TEMP" => 'T',
                    "MAINTAIN" => 'm',
                    "SET" => 's',
                    "ALTER SYSTEM" => 'A',
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "makeaclitem(): unrecognized privilege {other:?}"
                            ),
                        });
                    }
                };
                letters.push(letter);
                if grantable {
                    letters.push('*');
                }
            }
            let grantee = if grantee_is_public { "" } else { "admin" };
            Ok(Value::text(alloc::format!("{grantee}={letters}/admin")))
        }
        // Object-addressing probes — record-returning identity
        // resolvers used by dependency tooling (pg_depend joins).
        // SPG's catalog doesn't retain PG's classid/objid address
        // space; NULL keeps the queries parse-through.
        "pg_describe_object"
        | "pg_identify_object"
        | "pg_identify_object_as_address"
        | "pg_get_object_address" => Ok(Value::Null),
        // to_regclass(name) — REAL: resolves a table/view name to
        // its oid using the same synthetic map pg_class synthesizes
        // (16384 + position in table_names order), NULL when the
        // relation doesn't exist. The dominant caller shape is the
        // existence check Django/Alembic emit:
        //   SELECT to_regclass('tbl') IS NOT NULL
        "to_regclass" => {
            let name_arg = match args.first() {
                None | Some(Value::Null) => return Ok(Value::Null),
                Some(Value::Text(s)) => s.as_ref(),
                Some(_) => return Ok(Value::Null),
            };
            let Some(cat) = ctx.catalog else {
                return Ok(Value::Null);
            };
            // 9.0.1 (C9) — a written name becomes the KEY the registries are
            // keyed by. Stripping only a leading `public.` is the
            // single-schema rule, under which every `sa.x` missed.
            let bare = spg_sql::namespace::key_from_text(name_arg);
            let bare = bare.as_str();
            // v7.39 (read01 ruleutils.c) — to_regclass returns a DUAL-shape
            // regclass (oid + name); unknown system views keep the plain
            // name form (no oid space) and misses are NULL.
            if let Some(oid) = crate::eval::regclass_name_to_oid(cat, bare) {
                // 9.0.1 (C9) — written the way PostgreSQL writes it, by
                // the one rule. `bare` is a KEY, and its NUL separator
                // truncated `to_regclass('sa.t')::text` to `sa`.
                let shown = crate::system_catalog::relation_display_for_oid(cat, oid)
                    .unwrap_or_else(|| spg_sql::namespace::display_key(bare));
                return Ok(Value::RegClass(oid, shown.into()));
            }
            const SYSTEM_RELS: &[&str] = &[
                "pg_roles", "pg_user", "pg_tables", "pg_views", "pg_settings",
                "pg_stat_activity", "pg_stat_database", "pg_stat_user_tables",
            ];
            if SYSTEM_RELS.contains(&bare) {
                return Ok(Value::text(bare.to_string()));
            }
            Ok(Value::Null)
        }
        // to_regtype(name) — REAL for the builtin scalar map (the
        // same 38 names format_type renders); NULL for unknown.
        "to_regtype" => {
            let name_arg = match args.first() {
                None | Some(Value::Null) => return Ok(Value::Null),
                Some(Value::Text(s)) => s.to_lowercase(),
                Some(_) => return Ok(Value::Null),
            };
            let oid: Option<i64> = match name_arg.trim() {
                "bool" | "boolean" => Some(16),
                "bytea" => Some(17),
                "name" => Some(19),
                "int8" | "bigint" => Some(20),
                "int2" | "smallint" => Some(21),
                "int4" | "int" | "integer" => Some(23),
                "text" => Some(25),
                "oid" => Some(26),
                "json" => Some(114),
                "xml" => Some(142),
                "float4" | "real" => Some(700),
                "float8" | "double precision" => Some(701),
                "cidr" => Some(650),
                "inet" => Some(869),
                "macaddr" => Some(829),
                "macaddr8" => Some(774),
                "money" => Some(790),
                "bpchar" | "char" | "character" => Some(1042),
                "varchar" | "character varying" => Some(1043),
                "date" => Some(1082),
                "time" | "time without time zone" => Some(1083),
                "timestamp" | "timestamp without time zone" => Some(1114),
                "timestamptz" | "timestamp with time zone" => Some(1184),
                "interval" => Some(1186),
                "timetz" | "time with time zone" => Some(1266),
                "numeric" | "decimal" => Some(1700),
                "uuid" => Some(2950),
                "jsonb" => Some(3802),
                "tsvector" => Some(3614),
                "tsquery" => Some(3615),
                _ => None,
            };
            let _ = oid;
            // v7.39 (read01 regproc.c) — to_regtype returns a regtype,
            // which renders as the CANONICAL type name (PG); NULL for
            // unknown names.
            Ok(crate::conversions::regtype_canonical_name(&name_arg)
                .map_or(Value::Null, Value::text))
        }
        // to_regnamespace — 'public' and 'pg_catalog' exist.
        // v7.39 (read01 regproc.c) — to_regnamespace returns a
        // regnamespace, rendering as the schema NAME.
        "to_regnamespace" => match args.first() {
            None | Some(Value::Null) => Ok(Value::Null),
            Some(Value::Text(s)) => match s.as_ref() {
                "public" | "pg_catalog" | "information_schema" => {
                    Ok(Value::text(s.as_ref().to_string()))
                }
                _ => Ok(Value::Null),
            },
            Some(_) => Ok(Value::Null),
        },
        // v7.39 (read01 regproc.c) — to_regproc resolves against the
        // static pg_proc table; ambiguous / unknown names are NULL
        // (unlike the ::regproc cast, which errors).
        "to_regproc" => match args.first() {
            None | Some(Value::Null) => Ok(Value::Null),
            Some(Value::Text(s)) => {
                let bare = s.strip_prefix("pg_catalog.").unwrap_or(s.as_ref());
                // v7.39 (round 339, V63) — a USER function resolves too.
                // Only the static pg_proc table was consulted, so
                // to_regproc named its own functions NULL.
                // v7.39 (round 342, V65) — and it answers the regproc
                // shape, not a bare string: PG's `pg_typeof(to_regproc(…))`
                // is `regproc`, so `pg_proc.oid = to_regproc('f')` joins.
                if let Some(cat) = ctx.catalog
                    && cat.functions_named(bare).len() == 1
                {
                    let oid = crate::system_catalog::function_oid(cat, bare).unwrap_or(0);
                    return Ok(Value::RegProc(oid, bare.into()));
                }
                let hits = crate::system_catalog::PG_PROC_FUNCS
                    .iter()
                    .filter(|(_, n, ..)| *n == bare)
                    .count();
                if hits == 1 {
                    Ok(Value::text(bare.to_string()))
                } else {
                    Ok(Value::Null)
                }
            }
            Some(_) => Ok(Value::Null),
        },
        // Operator/role resolvers — the oid spaces queue with
        // system_catalog v7.40 widening.
        // v7.39 (round 339, V63) — to_regprocedure resolves a user
        // function by its signature; it answered NULL for every input.
        "to_regprocedure" => {
            let (Some(cat), Some(Value::Text(s))) = (ctx.catalog, args.first()) else {
                return Ok(Value::Null);
            };
            let raw = s.trim();
            let Some((nm, rest)) = raw.split_once('(') else {
                return Ok(Value::Null);
            };
            let want =
                crate::system_catalog::canonical_arg_types(&alloc::format!("({})", rest.trim_end_matches(')')));
            let bare = nm.trim().strip_prefix("public.").unwrap_or(nm.trim());
            Ok(cat
                .functions_named(bare)
                .iter()
                .find(|f| crate::system_catalog::canonical_arg_types(&f.args_repr) == want)
                .map_or(Value::Null, |f| {
                    let oid =
                        crate::system_catalog::function_oid_by_signature(cat, bare, &want)
                            .unwrap_or(0);
                    Value::RegProc(
                        oid,
                        alloc::format!(
                            "{bare}({})",
                            crate::system_catalog::canonical_arg_types(&f.args_repr)
                        )
                        .into(),
                    )
                }))
        }
        "to_regoper" | "to_regoperator" | "to_regrole" => Ok(Value::Null),
        // pg_client_encoding — SPG always speaks UTF8.
        "pg_client_encoding" => Ok(Value::text::<String>("UTF8".into())),
        // pg_is_in_recovery / pg_is_wal_replay_paused — replication /
        // recovery status probes. SPG is primary-only in the drop-in
        // model.
        "pg_is_in_recovery" | "pg_is_wal_replay_paused" => Ok(Value::Bool(false)),
        // v7.37.17 (17.6 siblings) — PG 13+ normalize(text [, form])
        // + is_normalized(text [, form]). Real Unicode normalization
        // via the unicode-normalization crate. Forms: NFC (default),
        // NFD, NFKC, NFKD.
        "normalize" | "is_normalized" => {
            if args.is_empty() || args.len() > 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let s = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "{name}() needs text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let form = if args.len() == 2 {
                match &args[1] {
                    Value::Null => return Ok(Value::Null),
                    Value::Text(f) => f.to_ascii_uppercase(),
                    _ => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "{name}(): form must be text"
                            ),
                        });
                    }
                }
            } else {
                alloc::string::String::from("NFC")
            };
            use unicode_normalization::UnicodeNormalization;
            let normalized: alloc::string::String = match form.as_str() {
                "NFC" => s.nfc().collect(),
                "NFD" => s.nfd().collect(),
                "NFKC" => s.nfkc().collect(),
                "NFKD" => s.nfkd().collect(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "{name}(): unknown form {other:?}; use NFC/NFD/NFKC/NFKD"
                        ),
                    });
                }
            };
            if name == "normalize" {
                Ok(Value::text(normalized))
            } else {
                Ok(Value::Bool(normalized == s))
            }
        }
        // to_ascii(text) — strip accents, keeping the base letters.
        // PG restricts this to LATIN1/LATIN2/LATIN9/WIN1250 source
        // encodings; SPG operates on the already-decoded string:
        // NFD-decompose, drop combining marks, keep the rest.
        "to_ascii" => {
            if args.is_empty() || args.len() > 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("to_ascii"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) {
                return Ok(Value::Null);
            }
            // v7.39 (read01 utils/adt, ascii.c) — PG's to_ascii only
            // converts FROM LATIN1/LATIN2/LATIN9/WIN1250; in a UTF8
            // database (SPG serves UTF8 only) it raises 0A000. The old
            // accent-stripping behaviour was an SPG invention PG never
            // performs.
            Err(EvalError::TypeMismatch {
                detail: alloc::string::String::from(
                    "encoding conversion from UTF8 to ASCII not supported",
                ),
            })
        }
        // cash_words(money) — spell out an amount in English words,
        // PG shape: 'One hundred and fourteen dollars and six cents'.
        // Accepts numeric-ish input (SPG stores money as numeric).
        "cash_words" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("cash_words"), types: arg_type_list(args) });
            }
            // Normalize the input to (dollars: i64, cents: i64).
            let (dollars, cents, negative) = match &args[0] {
                Value::Null => return Ok(Value::Null),
                // v7.38 (read01 P6.33) — the money type is i64 cents; split
                // into dollars + cents so `cash_words(x::money)` works (was
                // rejected as an unknown type).
                Value::Money(c) => {
                    let neg = *c < 0;
                    let abs = c.unsigned_abs();
                    ((abs / 100) as i64, (abs % 100) as i64, neg)
                }
                Value::Int(n) => (i64::from(n.unsigned_abs()), 0, *n < 0),
                Value::SmallInt(n) => (i64::from(n.unsigned_abs()), 0, *n < 0),
                Value::BigInt(n) => (n.wrapping_abs(), 0, *n < 0),
                Value::Float(f) => {
                    let neg = *f < 0.0;
                    let abs = if neg { -*f } else { *f };
                    let total_cents = (abs * 100.0 + 0.5) as i64;
                    (total_cents / 100, total_cents % 100, neg)
                }
                Value::Numeric { scaled, scale, .. } => {
                    let neg = *scaled < 0;
                    let abs = scaled.unsigned_abs();
                    let pow = 10u128.pow(u32::from(*scale));
                    let whole = (abs / pow) as i64;
                    let frac = abs % pow;
                    // Rescale the fraction to cents.
                    let cents = if *scale >= 2 {
                        (frac / 10u128.pow(u32::from(*scale) - 2)) as i64
                    } else {
                        (frac * 10u128.pow(2 - u32::from(*scale))) as i64
                    };
                    (whole, cents, neg)
                }
                Value::Text(s) => {
                    // Money text form like '$1,234.56' or '1.23'.
                    let cleaned: alloc::string::String = s
                        .chars()
                        .filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
                        .collect();
                    let neg = cleaned.starts_with('-');
                    let cleaned = cleaned.trim_start_matches('-');
                    let (whole_s, frac_s) =
                        cleaned.split_once('.').unwrap_or((cleaned, ""));
                    let whole: i64 = whole_s.parse().unwrap_or(0);
                    let mut frac_2 = alloc::string::String::from(frac_s);
                    frac_2.truncate(2);
                    while frac_2.len() < 2 {
                        frac_2.push('0');
                    }
                    let cents: i64 = frac_2.parse().unwrap_or(0);
                    (whole, cents, neg)
                }
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "cash_words() needs money/numeric, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            fn three_digits(n: i64, out: &mut alloc::string::String) {
                const ONES: [&str; 20] = [
                    "zero", "one", "two", "three", "four", "five", "six",
                    "seven", "eight", "nine", "ten", "eleven", "twelve",
                    "thirteen", "fourteen", "fifteen", "sixteen",
                    "seventeen", "eighteen", "nineteen",
                ];
                const TENS: [&str; 10] = [
                    "", "", "twenty", "thirty", "forty", "fifty", "sixty",
                    "seventy", "eighty", "ninety",
                ];
                let mut n = n;
                if n >= 100 {
                    out.push_str(ONES[(n / 100) as usize]);
                    out.push_str(" hundred");
                    n %= 100;
                    // v7.39 (round 521) — PG joins the hundreds with "and"
                    // when what follows is UNDER TWENTY, and with a plain
                    // space otherwise. Measured across a range, because two
                    // guesses from single examples were both wrong: first
                    // "always", which broke 1234 and 1234567, then "only in
                    // the last group", which broke 1234 again. The real rule
                    // has nothing to do with the group —
                    //
                    //   105 → one hundred AND five      120 → one hundred twenty
                    //   114 → one hundred AND fourteen  134 → one hundred thirty four
                    //   1114 → …one hundred AND fourteen
                    //   114000 → one hundred AND fourteen thousand
                    if n > 0 {
                        out.push_str(if n < 20 { " and " } else { " " });
                    }
                }
                if n >= 20 {
                    out.push_str(TENS[(n / 10) as usize]);
                    n %= 10;
                    if n > 0 {
                        out.push(' ');
                        out.push_str(ONES[n as usize]);
                    }
                } else if n > 0 {
                    out.push_str(ONES[n as usize]);
                }
            }
            fn spell(n: i64) -> alloc::string::String {
                if n == 0 {
                    return "zero".into();
                }
                const GROUPS: [&str; 7] = [
                    "", " thousand", " million", " billion", " trillion",
                    " quadrillion", " quintillion",
                ];
                // Split into groups of three digits, most significant
                // first.
                let mut parts: alloc::vec::Vec<(i64, usize)> =
                    alloc::vec::Vec::new();
                let mut rem = n;
                let mut group = 0usize;
                while rem > 0 {
                    let chunk = rem % 1000;
                    if chunk > 0 {
                        parts.push((chunk, group));
                    }
                    rem /= 1000;
                    group += 1;
                }
                let mut out = alloc::string::String::new();
                for (i, (chunk, group)) in parts.iter().rev().enumerate() {
                    if i > 0 {
                        out.push(' ');
                    }
                    three_digits(*chunk, &mut out);
                    out.push_str(GROUPS[*group]);
                }
                out
            }
            let mut words = alloc::string::String::new();
            if negative {
                words.push_str("minus ");
            }
            words.push_str(&spell(dollars));
            words.push_str(if dollars == 1 { " dollar" } else { " dollars" });
            words.push_str(" and ");
            words.push_str(&spell(cents));
            words.push_str(if cents == 1 { " cent" } else { " cents" });
            // PG capitalizes the first letter.
            let mut chars = words.chars();
            let capitalized: alloc::string::String = match chars.next() {
                Some(c) => c.to_uppercase().chain(chars).collect(),
                None => words,
            };
            Ok(Value::text(capitalized))
        }
        // v7.37.17 (17.6 siblings) — PG 13+ numeric scale helpers.
        //   scale(numeric)      — declared scale of the value
        //   min_scale(numeric)  — minimum scale to represent exactly
        //   trim_scale(numeric) — value with trailing zeroes removed
        "scale" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("scale"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Numeric { scale, .. } => Ok(Value::Int(i32::from(*scale))),
                // v7.39 (round 271) — the arbitrary-precision form was
                // missing here. It became reachable once a scale past
                // 255 could exist, e.g. round(1e-256, 300).
                Value::NumericBig(b) => Ok(Value::Int(i32::from(b.scale()))),
                Value::Int(_) | Value::SmallInt(_) | Value::BigInt(_) => {
                    Ok(Value::Int(0))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "scale() needs numeric, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        "min_scale" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("min_scale"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Numeric { scaled, scale, .. } => {
                    // Strip trailing zeroes off the scaled integer to
                    // find the minimal scale.
                    let mut s = *scale as i32;
                    let mut v = *scaled;
                    while s > 0 && v % 10 == 0 {
                        v /= 10;
                        s -= 1;
                    }
                    Ok(Value::Int(s))
                }
                Value::Int(_) | Value::SmallInt(_) | Value::BigInt(_) => {
                    Ok(Value::Int(0))
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "min_scale() needs numeric, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        "trim_scale" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("trim_scale"), types: arg_type_list(args) });
            }
            match &args[0] {
                Value::Null => Ok(Value::Null),
                Value::Numeric { scaled, scale, .. } => {
                    let mut s = *scale;
                    let mut v = *scaled;
                    while s > 0 && v % 10 == 0 {
                        v /= 10;
                        s -= 1;
                    }
                    Ok(Value::Numeric { scaled: v, scale: s , kind: spg_storage::NumericKind::Finite })
                }
                v @ (Value::Int(_) | Value::SmallInt(_) | Value::BigInt(_)) => {
                    Ok(v.clone().into_owned())
                }
                other => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "trim_scale() needs numeric, got {}",
                        crate::conversions::pg_type_name_for_error_opt(other.data_type())
                    ),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — PG 9.6+ num_nulls / num_nonnulls
        // variadic helpers. Count NULL / non-NULL args. Common in
        // CHECK constraints validating "exactly one of these
        // columns is set".
        "num_nulls" => {
            let n = args.iter().filter(|v| matches!(v, Value::Null)).count();
            Ok(Value::Int(n as i32))
        }
        // v7.39 (round 621) — `overlaps(s1, e1, s2, e2)`, the function
        // spelling of `(s1, e1) OVERLAPS (s2, e2)`. The operator form has
        // worked since the parser lowers it; the function form answered
        // `function overlaps(date, date, date, date) does not exist`, and it is
        // the spelling that survives a tool generating SQL from a function
        // catalogue.
        //
        // Same rule as the lowering: normalise each pair so start <= end (PG
        // takes the endpoints in either order), then the periods share a point
        // when `s1 < e2 AND s2 < e1` — half-open, so touching endpoints do not
        // overlap. A NULL anywhere makes it NULL.
        "overlaps" if args.len() == 4 => {
            if args.iter().any(Value::is_null) {
                return Ok(Value::Null);
            }
            let ord = |a: &Value<'_>, b: &Value<'_>| crate::orderby::value_cmp(a, b);
            let (s1, e1) = if ord(&args[0], &args[1]) == core::cmp::Ordering::Greater {
                (&args[1], &args[0])
            } else {
                (&args[0], &args[1])
            };
            let (s2, e2) = if ord(&args[2], &args[3]) == core::cmp::Ordering::Greater {
                (&args[3], &args[2])
            } else {
                (&args[2], &args[3])
            };
            Ok(Value::Bool(
                ord(s1, e2) == core::cmp::Ordering::Less
                    && ord(s2, e1) == core::cmp::Ordering::Less,
            ))
        }
        "num_nonnulls" => {
            let n = args.iter().filter(|v| !matches!(v, Value::Null)).count();
            Ok(Value::Int(n as i32))
        }
        // v7.37.17 (17.6 siblings) — pg_lsn operator support fns.
        // These accept text-form LSN strings (SPG doesn't have a
        // pg_lsn type yet; text is the wire format PG uses too).
        "pg_lsn_larger" | "pg_lsn_smaller" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            fn as_lsn(v: &Value<'_>) -> Result<Option<i64>, EvalError> {
                let s = match v {
                    Value::Null => return Ok(None),
                    Value::Text(s) => s.to_string(),
                    // v7.39 (round 653) — a `pg_lsn` value, which is what
                    // `'0/1'::pg_lsn` produces and what a `pg_lsn` column
                    // holds. This arm was missing, so the two functions
                    // refused their own type: the cast worked, the column
                    // worked, and `pg_lsn_larger('0/1'::pg_lsn, …)` answered
                    // "args must be text, got pg_lsn". Found while checking
                    // that every type the new pg_proc rows name is a type
                    // the engine can actually produce.
                    Value::PgLsn(raw) => {
                        return Ok(Some(i64::from_ne_bytes(raw.to_ne_bytes())));
                    }
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "pg_lsn_*(): args must be text or pg_lsn, got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                };
                let (hi, lo) = s.split_once('/').ok_or_else(|| {
                    EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "pg_lsn_*(): bad LSN {s:?}"
                        ),
                    }
                })?;
                let hi_u = u32::from_str_radix(hi, 16).map_err(|_| {
                    EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "pg_lsn_*(): bad LSN high {hi:?}"
                        ),
                    }
                })?;
                let lo_u = u32::from_str_radix(lo, 16).map_err(|_| {
                    EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "pg_lsn_*(): bad LSN low {lo:?}"
                        ),
                    }
                })?;
                Ok(Some(((hi_u as i64) << 32) | lo_u as i64))
            }
            let a = match as_lsn(&args[0])? {
                None => return Ok(Value::Null),
                Some(v) => v,
            };
            let b = match as_lsn(&args[1])? {
                None => return Ok(Value::Null),
                Some(v) => v,
            };
            let picked = if name == "pg_lsn_larger" {
                a.max(b)
            } else {
                a.min(b)
            };
            let hi = ((picked >> 32) & 0xFFFF_FFFF) as u32;
            let lo = (picked & 0xFFFF_FFFF) as u32;
            Ok(Value::text::<String>(alloc::format!("{hi:X}/{lo:X}")))
        }
        // pg_lsn_hash returns a hash for the LSN (for hash indexes).
        "pg_lsn_hash" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("pg_lsn_hash"), types: arg_type_list(args) });
            }
            let s = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.to_string(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "pg_lsn_hash(): needs text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            // Same FNV-1a hasher as hashtext.
            let mut h: u32 = 0x811c_9dc5;
            for b in s.as_bytes() {
                h ^= *b as u32;
                h = h.wrapping_mul(0x0100_0193);
            }
            Ok(Value::Int(h as i32))
        }
        // v7.37.17 (17.6 siblings) — SPG-specific introspection.
        // These aren't PG functions but SPG operators emit them
        // from spgctl / monitoring dashboards.
        "spg_version" => Ok(Value::text::<String>(
            alloc::format!("SPG {}", env!("CARGO_PKG_VERSION")),
        )),
        "spg_build_time" => {
            // Static build-time embedding.
            Ok(Value::text::<String>("2026-07".into()))
        }
        "spg_edition" => {
            Ok(Value::text::<String>("embedded".into()))
        }
        "spg_uptime_seconds" => {
            // Wall-clock uptime queues with v7.38 wall-clock
            // plumbing; return 0 for now.
            Ok(Value::BigInt(0))
        }
        // Alias set for PG-name compat.
        "pg_current_edition" => {
            Ok(Value::text::<String>("SPG-compat".into()))
        }
        // v7.37.17 (17.6 siblings) — pg_stat_statements support
        // functions. Callers emit these to reset stats + probe
        // the module's status. SETOF probes → NULL, reset ops
        // → NULL (void).
        "pg_stat_statements_info"
        | "pg_stat_statements_reset"
        | "pg_stat_statements_reset_shared_memory_stats" => Ok(Value::Null),
        // pg_stat_statements returns a large row per statement.
        // Scalar-surface NULL.
        "pg_stat_statements" => Ok(Value::Null),
        // pg_get_shmem_allocations — shared-memory allocation view
        // helper.
        "pg_get_shmem_allocations" => Ok(Value::Null),
        // pg_config — returns the compile-time config settings.
        // Already handled above via NULL; keep alt name.
        "pg_config_env" => Ok(Value::Null),
        // v7.37.17 (17.6 siblings) — extension introspection.
        // These SETOF functions are used by psql \dx + ORMs to
        // discover available extensions. Scalar-surface NULL so
        // scalar-context callers get parse-through.
        "pg_available_extensions"
        | "pg_available_extension_versions"
        | "pg_extension_update_paths"
        | "pg_visible_in_snapshot_txid" => Ok(Value::Null),
        // v8.0 — measured: PG types this one `void`; its neighbours in
        // the arm above return values.
        "pg_extension_config_dump" => Ok(Value::Void),
        // pg_load_extension is used by CREATE EXTENSION machinery.
        // Return void.
        "pg_load_extension" => Ok(Value::Null),
        // pg_extension_check_version returns the installed version
        // of an extension by name. SPG has no extensions yet.
        "pg_extension_check_version" | "extension_version" => Ok(Value::Null),
        // v7.37.17 (17.6 siblings) — bytea bitwise ops. Not built
        // into PG (bit strings have varbit ops) but common in
        // custom crypto/token pipelines that emit bytea XOR for
        // simple stream-cipher / mask ops.
        "bytea_xor" | "byteaxor" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            match (&args[0], &args[1]) {
                (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
                (Value::Bytes(a), Value::Bytes(b)) => {
                    if a.len() != b.len() {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "bytea_xor(): length mismatch {} vs {}",
                                a.len(),
                                b.len()
                            ),
                        });
                    }
                    let out: alloc::vec::Vec<u8> = a
                        .iter()
                        .zip(b.iter())
                        .map(|(x, y)| x ^ y)
                        .collect();
                    Ok(Value::Bytes(out.into()))
                }
                (a, b) => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "bytea_xor(): needs (bytea, bytea), got ({:?}, {:?})",
                        a.data_type(),
                        b.data_type()
                    ),
                }),
            }
        }
        // bytea_and / bytea_or — similar shape.
        "bytea_and" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("bytea_and"), types: arg_type_list(args) });
            }
            match (&args[0], &args[1]) {
                (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
                (Value::Bytes(a), Value::Bytes(b)) => {
                    if a.len() != b.len() {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "bytea_and(): length mismatch {} vs {}",
                                a.len(),
                                b.len()
                            ),
                        });
                    }
                    let out: alloc::vec::Vec<u8> = a
                        .iter()
                        .zip(b.iter())
                        .map(|(x, y)| x & y)
                        .collect();
                    Ok(Value::Bytes(out.into()))
                }
                _ => Err(EvalError::TypeMismatch {
                    detail: "bytea_and(): needs (bytea, bytea)".into(),
                }),
            }
        }
        "bytea_or" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("bytea_or"), types: arg_type_list(args) });
            }
            match (&args[0], &args[1]) {
                (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
                (Value::Bytes(a), Value::Bytes(b)) => {
                    if a.len() != b.len() {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "bytea_or(): length mismatch {} vs {}",
                                a.len(),
                                b.len()
                            ),
                        });
                    }
                    let out: alloc::vec::Vec<u8> = a
                        .iter()
                        .zip(b.iter())
                        .map(|(x, y)| x | y)
                        .collect();
                    Ok(Value::Bytes(out.into()))
                }
                _ => Err(EvalError::TypeMismatch {
                    detail: "bytea_or(): needs (bytea, bytea)".into(),
                }),
            }
        }
        // v7.37.17 (17.6 siblings) — CRC32 / CRC32C (Castagnoli).
        // Not built into PG but common in dblink/foreign-data
        // migration scripts and audit-log query helpers. Real
        // implementation via table-free polynomial.
        "crc32" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("crc32"), types: arg_type_list(args) });
            }
            let bytes: &[u8] = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.as_bytes(),
                Value::Bytes(b) => b.as_ref(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "crc32() needs text or bytea, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            // IEEE 802.3 polynomial 0xEDB88320.
            let mut crc: u32 = 0xFFFF_FFFF;
            for byte in bytes.iter() {
                crc ^= *byte as u32;
                for _ in 0..8 {
                    crc = (crc >> 1) ^ (0xEDB8_8320 & (0u32.wrapping_sub(crc & 1)));
                }
            }
            Ok(Value::BigInt(!crc as i64))
        }
        "crc32c" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("crc32c"), types: arg_type_list(args) });
            }
            let bytes: &[u8] = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.as_bytes(),
                Value::Bytes(b) => b.as_ref(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "crc32c() needs text or bytea, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            // Castagnoli polynomial 0x82F63B78.
            let mut crc: u32 = 0xFFFF_FFFF;
            for byte in bytes.iter() {
                crc ^= *byte as u32;
                for _ in 0..8 {
                    crc = (crc >> 1) ^ (0x82F6_3B78 & (0u32.wrapping_sub(crc & 1)));
                }
            }
            Ok(Value::BigInt(!crc as i64))
        }
        // v7.37.17 (17.6 siblings) — pg_stat_get_all_indexes /
        // _all_sequences family. Aggregate per-relation stats used
        // by monitoring exporters — return 0 counter.
        "pg_stat_get_last_scan"
        | "pg_stat_get_last_idx_scan"
        | "pg_stat_get_lastscan"
        | "pg_stat_get_lastidxscan" => Ok(Value::Null),
        // pg_stat_get_backend_userid variant (with real userid arg).
        // Already covered above; keep alt spelling.
        "pg_stat_get_backend_role" => Ok(Value::Null),
        // pg_stat_get_seq_scan_pos / _tid_scan — pg 17+ new counters
        // for scan-position tracking.
        "pg_stat_get_seq_scan_pos" | "pg_stat_get_tid_scan_pos" => {
            Ok(Value::BigInt(0))
        }
        // pg_stat_get_seq_tup_read / _idx_tup_fetch — tuple accessors
        // for per-table stat views.
        "pg_stat_get_seq_tup_read" | "pg_stat_get_idx_tup_fetch" | "pg_stat_get_idx_tup_read"
        | "pg_stat_get_idx_scan" | "pg_stat_get_seq_scan" => Ok(Value::BigInt(0)),
        // v7.37.17 (17.6 siblings) — pg_stat_get_wal / pg_stat_get_io
        // aggregate probes (PG 14+ / 16+). Both are SETOF probes;
        // scalar-surface NULL.
        "pg_stat_get_wal"
        | "pg_stat_get_io"
        | "pg_stat_get_activity_start_time"
        | "pg_stat_get_backend_query_start"
        | "pg_stat_get_backend_leader_pid"
        | "pg_stat_get_backend_pid_by_activity_start" => Ok(Value::Null),
        // pg_get_backend_memory_contexts / pg_backend_memory_contexts
        // covered separately as _memory_contexts.
        //
        // v7.37.17 (17.6 siblings) — pg_stat_get_recovery_prefetch:
        // recovery-prefetch tuning stats (PG 15+).
        "pg_stat_get_recovery_prefetch"
        | "pg_stat_get_recovery_prefetch_reset_time" => Ok(Value::BigInt(0)),
        // v7.37.17 (17.6 siblings) — pg_stat_get_checkpointer_*:
        // separate checkpointer stats view (PG 17+).
        "pg_stat_get_checkpointer_num_timed"
        | "pg_stat_get_checkpointer_num_requested"
        | "pg_stat_get_checkpointer_restartpoints_timed"
        | "pg_stat_get_checkpointer_restartpoints_requested"
        | "pg_stat_get_checkpointer_restartpoints_performed"
        | "pg_stat_get_checkpointer_write_time"
        | "pg_stat_get_checkpointer_sync_time"
        | "pg_stat_get_checkpointer_buffers_written"
        | "pg_stat_get_checkpointer_stat_reset_time" => Ok(Value::BigInt(0)),
        // v7.37.17 (17.6 siblings) — pg_stat_get_function_* family.
        // Per-function invocation stats for track_function_calls
        // observability. Real per-function tracking threads with
        // v7.38 observability epic.
        "pg_stat_get_function_calls"
        | "pg_stat_get_function_total_time"
        | "pg_stat_get_function_self_time"
        | "pg_stat_get_xact_function_calls"
        | "pg_stat_get_xact_function_total_time"
        | "pg_stat_get_xact_function_self_time" => Ok(Value::BigInt(0)),
        // v7.37.17 (17.6 siblings) — pg_stat_get_slru_blks_zeroed /
        // _blks_hit / _blks_read family. Buffer stats. All 0.
        "pg_stat_get_slru_blks_zeroed"
        | "pg_stat_get_slru_blks_hit"
        | "pg_stat_get_slru_blks_read"
        | "pg_stat_get_slru_blks_written"
        | "pg_stat_get_slru_blks_exists"
        | "pg_stat_get_slru_flushes"
        | "pg_stat_get_slru_truncates"
        | "pg_stat_get_slru_stat_reset_time" => Ok(Value::BigInt(0)),
        // v7.37.17 (17.6 siblings) — pg_lock_status / pg_locks
        // sibling probes. Return NULL until real lock tracking
        // threads with v7.38 MVCC.
        "pg_lock_status" => Ok(Value::Null),
        // pg_stat_get_progress_command emits the command name for
        // an in-progress background operation. NULL when idle.
        "pg_stat_get_progress_command"
        | "pg_stat_get_progress_relid"
        | "pg_stat_get_progress_datid"
        | "pg_stat_get_progress_pid" => Ok(Value::Null),
        // v7.37.17 (17.6 siblings) — recovery-control probes.
        // Streaming-replica orchestration tools (patroni, repmgr)
        // emit these.
        "pg_wal_replay_pause"
        | "pg_wal_replay_resume"
        | "pg_xlog_replay_pause"   // pre-PG 10 name
        | "pg_xlog_replay_resume" => Ok(Value::Void),
        "pg_get_wal_replay_pause_state" => {
            Ok(Value::text::<String>("not paused".into()))
        }
        // pg_stat_get_progress_info takes a text arg naming the
        // progress view (VACUUM/CLUSTER/CREATE_INDEX/ANALYZE/
        // BASEBACKUP/COPY). Already handled above via NULL; keep
        // the alt spelling for pg_stat_get_progress_info_start.
        "pg_stat_get_progress_info_start" => Ok(Value::Null),
        // pg_get_wait_event_type / _name — resolve wait event to
        // its category / description. Return the text.
        "pg_get_wait_event_type" => Ok(Value::text::<String>("Client".into())),
        "pg_get_wait_event_name" => Ok(Value::text::<String>("Idle".into())),
        // pg_wal_lsn_diff — WAL byte-position arithmetic. Return 0
        // until real LSN types land.
        // v7.37.17 (17.6 siblings) — real pg_wal_lsn_diff(a, b)
        // parses PG-format LSN strings ("hex/hex") and returns the
        // byte-count difference (a - b). SPG's WAL uses seq_no
        // internally, but ORM callers pass literal LSN text.
        "pg_wal_lsn_diff" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("pg_wal_lsn_diff"), types: arg_type_list(args) });
            }
            fn lsn_bytes(v: &Value<'_>) -> Result<Option<i64>, EvalError> {
                let s = match v {
                    Value::Null => return Ok(None),
                    Value::Text(s) => s.to_string(),
                    other => {
                        return Err(EvalError::TypeMismatch {
                            detail: alloc::format!(
                                "pg_wal_lsn_diff(): args must be text, got {}",
                                crate::conversions::pg_type_name_for_error_opt(other.data_type())
                            ),
                        });
                    }
                };
                let (hi, lo) = s.split_once('/').ok_or_else(|| {
                    EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "pg_wal_lsn_diff(): bad LSN {s:?}, expected 'hex/hex'"
                        ),
                    }
                })?;
                let hi_u32 = u32::from_str_radix(hi, 16).map_err(|_| {
                    EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "pg_wal_lsn_diff(): bad LSN high {hi:?}"
                        ),
                    }
                })?;
                let lo_u32 = u32::from_str_radix(lo, 16).map_err(|_| {
                    EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "pg_wal_lsn_diff(): bad LSN low {lo:?}"
                        ),
                    }
                })?;
                Ok(Some(((hi_u32 as i64) << 32) | lo_u32 as i64))
            }
            let a = match lsn_bytes(&args[0])? {
                None => return Ok(Value::Null),
                Some(v) => v,
            };
            let b = match lsn_bytes(&args[1])? {
                None => return Ok(Value::Null),
                Some(v) => v,
            };
            Ok(Value::BigInt(a - b))
        }
        // version() — the PG-compatible banner (canned wire layer was
        // dismantled; the engine is the single source).
        // v7.39 — dialect-aware. A MySQL client asking `version()` used to
        // be told `PostgreSQL …`, which every driver that branches on it
        // reads as the wrong product.
        "version" => Ok(Value::text(if ctx.mysql_dialect {
            crate::MYSQL_SERVER_VERSION
        } else {
            crate::PG_VERSION_STRING
        })),
        // v7.17.0 Phase 3.P0-30 — session / introspection functions.
        // Engine-level dispatch so these compose inside expressions
        // (`WHERE schemaname = current_schema()`, `SELECT *,
        // database() AS db FROM t`) — the pgwire layer's canned
        // shortcuts only catch the bare top-level SELECT shape.
        // SPG is single-database + single-schema; the values
        // mirror the wire-layer canned defaults.
        // v7.39 (read01 misc.c) — the connection's database name (the
        // wire layer records it in the session GUC map at startup);
        // "spg" stays the embedded default.
        "current_database" => Ok(Value::text(
            ctx.session_gucs
                .and_then(|g| g.get("spg.database"))
                .cloned()
                .unwrap_or_else(|| String::from("spg")),
        )),
        // v7.39.2 — MySQL's spelling answers NULL when no database has
        // been selected, where PostgreSQL's always names one. Measured on
        // MySQL 9.7.2: a connection opened without a database answers
        // NULL, and after `USE myapp` it answers `myapp`. SPG answered
        // the constant `spg` in all three states.
        "database" | "schema" => Ok(ctx
            .session_gucs
            .and_then(|g| g.get("spg.database"))
            .filter(|d| !d.is_empty())
            .map_or_else(
                || {
                    // NULL only for a session that speaks MySQL, where a
                    // connection really can have no database. The embedded
                    // engine is not a MySQL client and keeps the `spg`
                    // default it has always answered.
                    if ctx.mysql_dialect {
                        Value::Null
                    } else {
                        Value::text("spg")
                    }
                },
                |d| Value::text(d.clone()),
            )),
        // v7.39 (round 320, V53) — the first EXISTING schema on the
        // session's search_path, as PG resolves it: `SET search_path TO
        // app` reports `app` once that schema exists and NULL while it
        // does not. This was hardcoded "public", so it ignored the
        // client's own search_path (and pgwire canned the same constant a
        // layer above, which round 320 removed).
        "current_schema" => {
            let path = ctx
                .session_gucs
                .and_then(|g| g.get("search_path"))
                .map(String::as_str)
                .unwrap_or("\"$user\", public");
            let me = session_user_from_ctx(ctx);
            let first = path.split(',').find_map(|raw| {
                let name = raw.trim().trim_matches('"');
                let name = if name == "$user" { me.as_str() } else { name };
                if name.is_empty() {
                    return None;
                }
                match ctx.catalog {
                    Some(cat) if !cat.schema_exists(name) => None,
                    _ => Some(alloc::string::String::from(name)),
                }
            });
            Ok(first.map_or(Value::Null, Value::text))
        }
        // v7.39 (RLS) — current_user / user follow `SET ROLE`; session_user is
        // the login identity (unaffected by SET ROLE). Both default to admin.
        "current_user" | "user" => Ok(Value::text(current_role_from_ctx(ctx))),
        "session_user" => Ok(Value::text(session_user_from_ctx(ctx))),
        // v7.37.17 (17.6 siblings) — SQL:2003 spelling variants.
        // CURRENT_CATALOG is the SQL-standard synonym for
        // CURRENT_DATABASE; CURRENT_ROLE is the SQL-standard synonym
        // for CURRENT_USER. pg_dump uses them in a few places
        // (SECURITY LABEL FOR / event-trigger owner assignment)
        // and PG psql accepts both. Mirror CURRENT_DATABASE /
        // CURRENT_USER so drivers that emit the SQL-standard names
        // don't get "unknown function" errors.
        "current_catalog" => Ok(Value::text("spg")),
        "current_role" => Ok(Value::text(current_role_from_ctx(ctx))),
        // v7.37.43-T4 — PG advisory locks. SPG is single-writer +
        // single-process; the engine holds its own exclusive RwLock
        // on the write path, so there's no concurrent-writer race
        // for advisory locks to mediate. `sqlx::migrate!()` issues
        // `pg_advisory_lock($1)` / `pg_advisory_unlock($1)` around
        // its migration set so two parallel migrators don't double-
        // apply; under SPG semantics those calls become no-ops that
        // return `void` / `bool true` per PG's signatures, so the
        // sqlx migration pipeline runs end-to-end. Same applies to
        // every drop-in customer (mailrs, sentori, any sqlx-shaped
        // app) — they get advisory-lock acceptance for free without
        // a customer-side code change. Reservation-level functions
        // (`pg_try_advisory_lock` / `_unlock_all`) match the same
        // contract — true on lock attempt, true on unlock, void on
        // unlock_all — because under single-writer there's nothing
        // a real lock would block.
        // v7.39 (round 279) — REAL advisory locks, keyed in the shared
        // engine by the announcing session.
        //
        // The stub they replace returned `true` unconditionally, on the
        // reasoning that "SPG is single-writer, so there is no
        // concurrent-writer race for advisory locks to mediate". That
        // holds for a single STATEMENT. An advisory lock guards a
        // logical section spanning several — sqlx::migrate!(), the
        // example the old comment named, does check-then-apply — and
        // SPG's per-statement write lock does not stop two connections
        // interleaving between statements. Both migrators got `true`
        // and both applied.
        "pg_advisory_lock" | "pg_advisory_xact_lock" | "pg_advisory_lock_shared"
        | "pg_advisory_xact_lock_shared" => {
            // Reached only if the statement-level pre-pass did not
            // rewrite this call (an expression shape it does not walk).
            // Returning void keeps the old accept-everything behaviour
            // rather than failing the statement.
            let _ = args;
            Ok(Value::Void)
        }
        "pg_try_advisory_lock" | "pg_try_advisory_xact_lock" | "pg_try_advisory_lock_shared"
        | "pg_try_advisory_xact_lock_shared"
        | "pg_advisory_unlock"
        | "pg_advisory_unlock_shared" => Ok(Value::Bool(true)),
        "pg_advisory_unlock_all" => Ok(Value::Void),
        // v8.0 — the sleep itself is served by the host (see
        // `sequence::eval_sleep_call`, which records the request before
        // this dispatch runs); what is left here is the RETURN VALUE.
        //
        // It is `void`, not NULL. Measured on PG 18.6:
        // `SELECT pg_sleep(0.001) IS NULL` -> f and
        // `pg_typeof(pg_sleep(0.001))` -> void, while answering NULL
        // here made both come out the other way. The comment this
        // replaces said "return void (NULL)", which is two different
        // things written as if they were one.
        "pg_sleep" | "pg_sleep_for" | "pg_sleep_until" => Ok(Value::Void),
        // pg_xact_commit_timestamp(xid) — commit-timestamp
        // extension probe (typically off by default). Return NULL.
        "pg_xact_commit_timestamp" | "pg_last_committed_xact" => Ok(Value::Null),
        // pg_current_wal_lsn / pg_current_wal_flush_lsn /
        // pg_current_wal_insert_lsn — return NULL (SPG's WAL
        // uses seq_no instead of PG-style LSN bytes; the real
        // mapping queues with the replication-protocol RFC).
        // v7.37.17 (17.6 siblings) — return the PG text-form LSN
        // "0/0" instead of NULL. postgres_exporter / pgpool-II /
        // orchestrators expect a text value even from a fresh
        // instance, so NULL causes false-positive alerts. Real
        // seq_no ↔ LSN mapping threads with the replication-
        // protocol RFC.
        // v7.39 (round 476) — the WAL's real byte position when there is a
        // WAL. It answered the literal "0/0" forever, so a monitor watching
        // WAL progress saw an instance that had never written anything, and
        // `pg_wal_lsn_diff` over two samples was always zero. SPG's WAL is a
        // file and its length IS an LSN in every sense a monitor uses one.
        // Embedded, or a server started without a WAL, still answers 0/0 —
        // there, nothing is being written and that is the truth.
        "pg_current_wal_lsn"
        | "pg_current_wal_flush_lsn"
        | "pg_current_wal_insert_lsn"
        | "pg_last_wal_receive_lsn"
        | "pg_last_wal_replay_lsn" => {
            let pos = ctx.wal_lsn_fn.map_or(0, |f| f());
            Ok(Value::text(format!("{:X}/{:X}", pos >> 32, pos & 0xFFFF_FFFF)))
        }
        // pg_last_xact_replay_timestamp — replica lag probe.
        "pg_last_xact_replay_timestamp" => Ok(Value::Null),
        // Range bound predicates — real text-form parsing. SPG
        // stores ranges in PG's canonical text form '[a,b)' /
        // '(a,b]' / 'empty'; the predicates read the brackets and
        // bound emptiness directly. (These returned constant false
        // before, which was wrong for the canonical '[a,b)' form
        // where lower_inc is true.)
        "lower_inc" | "upper_inc" | "lower_inf" | "upper_inf" | "isempty" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let s = match &args[0] {
                Value::Null => return Ok(Value::Null),
                Value::Text(s) => s.trim(),
                // v7.39 (read01 multirangetypes.c) — multirange predicates.
                Value::Multirange { ranges, .. } => {
                    let result = match name {
                        "isempty" => ranges.is_empty(),
                        "lower_inc" => ranges.first().is_some_and(|s| s.lower_inc && s.lower.is_some()),
                        "upper_inc" => ranges.last().is_some_and(|s| s.upper_inc && s.upper.is_some()),
                        "lower_inf" => ranges.first().is_some_and(|s| s.lower.is_none()),
                        "upper_inf" => ranges.last().is_some_and(|s| s.upper.is_none()),
                        _ => unreachable!(),
                    };
                    return Ok(Value::Bool(result));
                }
                // Real Range values (from the constructor functions)
                // answer directly off the bounds.
                Value::Range {
                    lower,
                    upper,
                    lower_inc,
                    upper_inc,
                    empty,
                    ..
                } => {
                    let result = match name {
                        "isempty" => *empty,
                        "lower_inc" => !empty && *lower_inc && lower.is_some(),
                        "upper_inc" => !empty && *upper_inc && upper.is_some(),
                        "lower_inf" => !empty && lower.is_none(),
                        "upper_inf" => !empty && upper.is_none(),
                        _ => unreachable!(),
                    };
                    return Ok(Value::Bool(result));
                }
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "{name}() needs range text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            if s.eq_ignore_ascii_case("empty") {
                // PG: all four bound predicates are false on the
                // empty range; isempty is true.
                return Ok(Value::Bool(name == "isempty"));
            }
            if name == "isempty" {
                return Ok(Value::Bool(false));
            }
            // Split '[lo,hi)' into (bracket, lo, hi, closer).
            let opener = s.chars().next();
            let closer = s.chars().last();
            let inner = &s[1..s.len().saturating_sub(1)];
            let (lo, hi) = inner.split_once(',').unwrap_or((inner, ""));
            let result = match name {
                "lower_inc" => opener == Some('[') && !lo.trim().is_empty(),
                "upper_inc" => closer == Some(']') && !hi.trim().is_empty(),
                "lower_inf" => lo.trim().is_empty(),
                "upper_inf" => hi.trim().is_empty(),
                _ => unreachable!(),
            };
            Ok(Value::Bool(result))
        }
        // range_adjacent(a, b) — the `-|-` operator: the ranges touch at
        // exactly one bound with no gap and no overlap.
        "range_adjacent" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("range_adjacent"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) || matches!(args[1], Value::Null) {
                return Ok(Value::Null);
            }
            match super::binop::range_adjacent_pair(&args[0], &args[1]) {
                Some(b) => Ok(Value::Bool(b)),
                None => Err(EvalError::TypeMismatch {
                    detail: "range_adjacent() takes 2 range args".into(),
                }),
            }
        }
        // range_merge(a, b) — the smallest range containing both.
        // Numeric bounds compare numerically, others lexically.
        "range_merge" => {
            // v7.39 (read01 multirangetypes.c) — range_merge(multirange):
            // the smallest range spanning the whole multirange.
            if args.len() == 1 {
                return match &args[0] {
                    Value::Null => Ok(Value::Null),
                    Value::Multirange { kind, ranges } => {
                        if ranges.is_empty() {
                            return Ok(Value::Range {
                                kind: *kind,
                                lower: None,
                                upper: None,
                                lower_inc: false,
                                upper_inc: false,
                                empty: true,
                            });
                        }
                        let first = &ranges[0];
                        let last = &ranges[ranges.len() - 1];
                        Ok(Value::Range {
                            kind: *kind,
                            lower: first.lower.clone(),
                            upper: last.upper.clone(),
                            lower_inc: first.lower_inc,
                            upper_inc: last.upper_inc,
                            empty: false,
                        })
                    }
                    other => Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "range_merge() single-argument form needs a multirange, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                };
            }
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("range_merge"), types: arg_type_list(args) });
            }
            // Typed range values (the common `range_merge(int4range(...), ...)`
            // shape) merge via the range machinery in `binop`.
            if matches!(args[0], Value::Range { .. }) || matches!(args[1], Value::Range { .. }) {
                if matches!(args[0], Value::Null) || matches!(args[1], Value::Null) {
                    return Ok(Value::Null);
                }
                if let Some(v) = super::binop::range_merge_pair(&args[0], &args[1]) {
                    return Ok(v);
                }
            }
            let (a, b) = match (&args[0], &args[1]) {
                (Value::Null, _) | (_, Value::Null) => return Ok(Value::Null),
                (Value::Text(a), Value::Text(b)) => (a.trim(), b.trim()),
                _ => {
                    return Err(EvalError::TypeMismatch {
                        detail: "range_merge() takes 2 range TEXT args".into(),
                    });
                }
            };
            if a.eq_ignore_ascii_case("empty") {
                return Ok(Value::text(b.to_string()));
            }
            if b.eq_ignore_ascii_case("empty") {
                return Ok(Value::text(a.to_string()));
            }
            // (opener, lo, hi, closer) from '[lo,hi)'.
            fn split_range(s: &str) -> (char, &str, &str, char) {
                let opener = s.chars().next().unwrap_or('[');
                let closer = s.chars().last().unwrap_or(')');
                let inner = &s[1..s.len().saturating_sub(1)];
                let (lo, hi) = inner.split_once(',').unwrap_or((inner, ""));
                (opener, lo.trim(), hi.trim(), closer)
            }
            // less-than for bounds: numeric when both parse, else
            // lexicographic.
            fn bound_lt(x: &str, y: &str) -> bool {
                match (x.parse::<f64>(), y.parse::<f64>()) {
                    (Ok(fx), Ok(fy)) => fx < fy,
                    _ => x < y,
                }
            }
            let (op_a, lo_a, hi_a, cl_a) = split_range(a);
            let (op_b, lo_b, hi_b, cl_b) = split_range(b);
            // Lower bound: -inf (empty) wins; then the smaller
            // value; on tie the inclusive bracket wins.
            let (lo, op) = if lo_a.is_empty() || lo_b.is_empty() {
                ("", '(')
            } else if bound_lt(lo_a, lo_b) {
                (lo_a, op_a)
            } else if bound_lt(lo_b, lo_a) {
                (lo_b, op_b)
            } else {
                (lo_a, if op_a == '[' || op_b == '[' { '[' } else { '(' })
            };
            let (hi, cl) = if hi_a.is_empty() || hi_b.is_empty() {
                ("", ')')
            } else if bound_lt(hi_b, hi_a) {
                (hi_a, cl_a)
            } else if bound_lt(hi_a, hi_b) {
                (hi_b, cl_b)
            } else {
                (hi_a, if cl_a == ']' || cl_b == ']' { ']' } else { ')' })
            };
            Ok(Value::text(alloc::format!("{op}{lo},{hi}{cl}")))
        }
        // v7.37.14 (B6.5) — PG `pg_blocking_pids(pid)` returns the
        // array of pids currently blocking `pid`. SPG's single-
        // writer + Arc-snapshot model means there is no per-tuple
        // lock chain to walk (write-lock contention is at most
        // 1-deep, fully observable via spg_stat_activity.wait_event).
        // Until v7.37.15 lands per-row tuple locks, this function
        // always returns NULL — but its presence keeps PG-shaped
        // monitoring queries (`SELECT pg_blocking_pids(pid)`)
        // syntactically valid against SPG. Tests / dashboards
        // written today against this surface keep working when
        // v7.37.15 starts populating real chains.
        "pg_blocking_pids" => Ok(Value::Null),
        // v7.37.16 (16.12) — PG partition catalog scalar functions.
        // PG `pg_partition_root(regclass)` returns the top-most
        // ancestor of a partition (a partition PARENT is its own
        // root). SPG's catalog only knows table names (not OIDs), so
        // we take TEXT. v7.39 (round 770, F31 tranche 6 #174) — a
        // PLAIN table answers NULL, PG18-measured; the walk helper
        // used to return the table itself under a comment claiming
        // that matched PG.
        "pg_partition_root" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("pg_partition_root"), types: arg_type_list(args) });
            }
            let name = match &args[0] {
                Value::Text(s) => s.to_string(),
                Value::Null => return Ok(Value::Null),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "pg_partition_root() arg must be TEXT, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let Some(cat) = ctx.catalog else {
                return Ok(Value::Null);
            };
            // Plain table (no partition role either way) → NULL.
            if cat
                .get(&name)
                .is_some_and(|t| t.schema().partition_role.is_none())
            {
                return Ok(Value::Null);
            }
            Ok(match crate::partition_walks::root_of(cat, &name) {
                Some(root) => Value::text::<String>(root),
                None => Value::Null,
            })
        }
        // PG `pg_partition_ancestors(regclass)` is set-returning;
        // SPG's scalar form returns a comma-separated TEXT (no SRF
        // surface yet). The ordered chain from leaf → root mirrors
        // PG's row order; same semantics for a non-partition table
        // (single-row containing the input name).
        "pg_partition_ancestors" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("pg_partition_ancestors"), types: arg_type_list(args) });
            }
            let name = match &args[0] {
                Value::Text(s) => s.to_string(),
                Value::Null => return Ok(Value::Null),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "pg_partition_ancestors() arg must be TEXT, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let Some(cat) = ctx.catalog else {
                return Ok(Value::Null);
            };
            let chain = crate::partition_walks::ancestors_of(cat, &name);
            if chain.is_empty() {
                return Ok(Value::Null);
            }
            Ok(Value::text::<String>(chain.join(",")))
        }
        // v7.37.22 (22.4) — PG amcheck extension scalar surface.
        // PG ships `bt_index_check(regclass)` (validate BTree
        // structural invariants — sibling links, key ordering, leaf
        // page consistency) and `verify_heapam(regclass)` (validate
        // heap tuple visibility + dead-row consistency).
        //
        // SPG's storage model differs (PersistentVec rows + parallel
        // RowHeader vec), so the checks are different — but the
        // PG-compatible function names + return-NULL-on-success
        // contract let monitoring queries against PG move over
        // without changes.
        //
        // Each function takes a table name (TEXT) and returns NULL
        // on a clean check or a TEXT message describing the first
        // issue found.
        "bt_index_check" | "spg_bt_index_check" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let table = match &args[0] {
                Value::Text(s) => s.to_string(),
                Value::Null => return Ok(Value::Null),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "{name}() arg must be TEXT, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let Some(cat) = ctx.catalog else {
                return Ok(Value::Null);
            };
            Ok(match crate::amcheck::check_btree_indices(cat, &table) {
                Ok(()) => Value::Null,
                Err(msg) => Value::text::<String>(msg),
            })
        }
        "verify_heapam" | "spg_verify_heapam" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from(name), types: arg_type_list(args) });
            }
            let table = match &args[0] {
                Value::Text(s) => s.to_string(),
                Value::Null => return Ok(Value::Null),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "{name}() arg must be TEXT, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    });
                }
            };
            let Some(cat) = ctx.catalog else {
                return Ok(Value::Null);
            };
            Ok(match crate::amcheck::check_heap_invariants(cat, &table) {
                Ok(()) => Value::Null,
                Err(msg) => Value::text::<String>(msg),
            })
        }
        // v7.17.0 Phase 3.P0-31 — `pg_typeof(any)` returns the
        // canonical PG lowercase type name. sqlx / SQLAlchemy /
        // Diesel emit this during describe; generic ORMs may
        // branch on it (`CASE WHEN pg_typeof(x) = 'jsonb' ...`).
        // NULL has no resolved value-level type → 'unknown' per
        // PG semantics.
        "pg_typeof" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("pg_typeof"), types: arg_type_list(args) });
            }
            Ok(Value::text::<String>(pg_typeof_name(&args[0]).into()))
        }
        // v7.17.0 — `nextval` / `currval` / `setval` are handled
        // at the top of this match against the SequenceResolver.
        // `lastval()` (no-arg session memory) still degrades to
        // NULL pending a Phase 1.1b session tracker.
        // lastval() is intercepted by the sequence pre-resolver
        // (sequence.rs) before eval; reaching this arm means a
        // read-only context with no resolver — NULL keeps it
        // parseable.
        "lastval" => Ok(Value::Null),
        // v7.37.17 (17.6 siblings) — pg_sequence_last_value(regclass)
        // returns the sequence's most-recent value or NULL if not
        // yet advanced — REAL: reads the catalog's SequenceDef
        // (the pg_sequences view's last_value source). Missing
        // sequence or never advanced (is_called=false) → NULL,
        // matching PG.
        "pg_sequence_last_value" => {
            let name_arg = match args.first() {
                None | Some(Value::Null) => return Ok(Value::Null),
                Some(Value::Text(s)) => s.as_ref(),
                Some(_) => return Ok(Value::Null),
            };
            let Some(cat) = ctx.catalog else {
                return Ok(Value::Null);
            };
            // 9.0.1 (C9) — a written name becomes the KEY the registries are
            // keyed by. Stripping only a leading `public.` is the
            // single-schema rule, under which every `sa.x` missed.
            let bare = spg_sql::namespace::key_from_text(name_arg);
            let bare = bare.as_str();
            match cat.sequence_current_value(bare) {
                Ok(v) => Ok(Value::BigInt(v)),
                Err(_) => Ok(Value::Null),
            }
        }
        // pg_sequence_parameters(oid) returns a row with (start,
        // minimum, maximum, increment, cycle, cache, data_type).
        // Scalar surface returns NULL; the real row-shape is only
        // useful through the pg_sequence catalog view.
        "pg_sequence_parameters" => Ok(Value::Null),
        // 9.0.0 — the rest of pg_trgm's callable surface: the two word
        // variants and the ten wrapper functions its operators are built
        // from. Each wrapper is one of three shapes over one of three
        // scores, and the commutator ones score the arguments the other
        // way round — measured on PG 18.6, where `'cat' <% 'hat cat'` is
        // true and `'hat cat' <% 'cat'` is false.
        "word_similarity"
        | "strict_word_similarity"
        | "similarity_op"
        | "similarity_dist"
        | "word_similarity_op"
        | "word_similarity_commutator_op"
        | "word_similarity_dist_op"
        | "word_similarity_dist_commutator_op"
        | "strict_word_similarity_op"
        | "strict_word_similarity_commutator_op"
        | "strict_word_similarity_dist_op"
        | "strict_word_similarity_dist_commutator_op" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity {
                    name: alloc::string::String::from(name),
                    types: arg_type_list(args),
                });
            }
            if matches!(args[0], Value::Null) || matches!(args[1], Value::Null) {
                return Ok(Value::Null);
            }
            let mut text_arg = |v: &Value<'_>| -> Result<alloc::string::String, EvalError> {
                match v {
                    Value::Text(s) => Ok(s.to_string()),
                    other => Err(EvalError::TypeMismatch {
                        detail: format!(
                            "{name}() needs text, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                }
            };
            let a = text_arg(&args[0])?;
            let b = text_arg(&args[1])?;
            let score = match name {
                "similarity_op" | "similarity_dist" => spg_storage::trgm::similarity(&a, &b),
                "word_similarity" | "word_similarity_op" | "word_similarity_dist_op" => {
                    spg_storage::trgm::word_similarity(&a, &b)
                }
                "word_similarity_commutator_op" | "word_similarity_dist_commutator_op" => {
                    spg_storage::trgm::word_similarity(&b, &a)
                }
                "strict_word_similarity"
                | "strict_word_similarity_op"
                | "strict_word_similarity_dist_op" => {
                    spg_storage::trgm::strict_word_similarity(&a, &b)
                }
                _ => spg_storage::trgm::strict_word_similarity(&b, &a),
            };
            #[allow(clippy::cast_possible_truncation)]
            let score = score as f32;
            match name {
                "similarity_op" => Ok(Value::Bool(score >= trgm_threshold(ctx, name))),
                "word_similarity_op"
                | "word_similarity_commutator_op"
                | "strict_word_similarity_op"
                | "strict_word_similarity_commutator_op" => {
                    Ok(Value::Bool(score >= trgm_threshold(ctx, name)))
                }
                "word_similarity" | "strict_word_similarity" => Ok(Value::Real(score)),
                // The `*_dist` wrappers are what the distance operators
                // call: PG's distance is one minus the similarity.
                _ => Ok(Value::Real(1.0 - score)),
            }
        }
        // 9.0.0 — pg_trgm's threshold pair. `show_limit()` reads the GUC
        // `SET pg_trgm.similarity_threshold` writes; `set_limit(real)` is
        // the deprecated writer, and the statement-level path in
        // `execute.rs` is what makes it stick (same shape as
        // `set_config`). Reached here it still answers the value, which
        // is what PG's `set_limit` returns.
        "show_limit" | "set_limit" => {
            let want = usize::from(name == "set_limit");
            if args.len() != want {
                return Err(EvalError::WrongArity {
                    name: alloc::string::String::from(name),
                    types: arg_type_list(args),
                });
            }
            if name == "set_limit" {
                #[allow(clippy::cast_possible_truncation)]
                return match &args[0] {
                    Value::Null => Ok(Value::Null),
                    Value::Real(v) => Ok(Value::Real(*v)),
                    Value::Float(v) => Ok(Value::Real(*v as f32)),
                    Value::SmallInt(n) => Ok(Value::Real(f32::from(*n))),
                    Value::Int(n) => Ok(Value::Real(*n as f32)),
                    Value::Numeric { scaled, scale, .. } => Ok(Value::Real(
                        (*scaled as f64 / f64_powi(10.0, i32::from(*scale))) as f32,
                    )),
                    // PG resolves the untyped literal to `real` and fails in
                    // the CAST, so the sentence is the cast's, not the
                    // function's: measured `set_limit('x')` →
                    // `invalid input syntax for type real: "x"`.
                    Value::Text(t) => match t.trim().parse::<f32>() {
                        Ok(v) => Ok(Value::Real(v)),
                        Err(_) => Err(EvalError::TypeMismatch {
                            detail: format!(
                                "invalid input syntax for type real: \"{}\"",
                                t.as_ref()
                            ),
                        }),
                    },
                    other => Err(EvalError::TypeMismatch {
                        detail: format!(
                            "set_limit() needs real, got {}",
                            crate::conversions::pg_type_name_for_error_opt(other.data_type())
                        ),
                    }),
                };
            }
            Ok(Value::Real(trgm_threshold(ctx, "similarity_op")))
        }
        // v7.15.0 — pg_trgm: similarity, show_trgm. Match PG
        // semantics: similarity returns Jaccard of trigram sets;
        // show_trgm returns the trigram set as TEXT[]. NULL on
        // any NULL arg.
        "similarity" => {
            if args.len() != 2 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("similarity"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) || matches!(args[1], Value::Null) {
                return Ok(Value::Null);
            }
            let a = match &args[0] {
                Value::Text(s) => s.as_ref(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!("similarity() needs text, got {}", crate::conversions::pg_type_name_for_error_opt(other.data_type())),
                    });
                }
            };
            let b = match &args[1] {
                Value::Text(s) => s.as_ref(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!("similarity() needs text, got {}", crate::conversions::pg_type_name_for_error_opt(other.data_type())),
                    });
                }
            };
            // v7.39 (round 766, F31 tranche 4 #107) — PG returns REAL
            // (f32) and prints float4 digits (`0.33333334`); the old
            // f64 answer showed 16 digits and typed double precision.
            #[allow(clippy::cast_possible_truncation)]
            Ok(Value::Real(spg_storage::trgm::similarity(a, b) as f32))
        }
        "show_trgm" => {
            if args.len() != 1 {
                return Err(EvalError::WrongArity { name: alloc::string::String::from("show_trgm"), types: arg_type_list(args) });
            }
            if matches!(args[0], Value::Null) {
                return Ok(Value::Null);
            }
            let s = match &args[0] {
                Value::Text(s) => s.as_ref(),
                other => {
                    return Err(EvalError::TypeMismatch {
                        detail: format!("show_trgm() needs text, got {}", crate::conversions::pg_type_name_for_error_opt(other.data_type())),
                    });
                }
            };
            // PG returns the trigram set sorted lexicographically.
            // `extract_trigrams` already returns a BTreeSet so the
            // order is canonical.
            // r1019 — trigrams are `[u8; 3]` now; show_trgm is the one caller
            // that genuinely wants them as text, so it is the one that pays
            // for the strings.
            // 9.0.0 — PG's array order compares the three bytes as SIGNED
            // chars, which puts a hashed trigram (first byte ≥ 0x80) ahead
            // of a printable one. The set itself is ordered unsigned.
            let mut ordered: Vec<spg_storage::trgm::Trigram> =
                spg_storage::trgm::extract_trigrams(s).into_iter().collect();
            ordered.sort_by_key(spg_storage::trgm::signed_order);
            let trigrams: Vec<Option<String>> = ordered
                .iter()
                .map(|t| Some(spg_storage::trgm::trigram_key(t).into_owned()))
                .collect();
            Ok(Value::TextArray(trigrams))
        }
        other => {
            // v7.38 (read01) — function-style typecast: PG treats `typename(expr)`
            // as shorthand for `expr::typename` (`int4('5')`, `float8('1.5')`,
            // `text(42)`, `circle('<(0,0),5>')`, `box('...')`). Fall back to it
            // when the unmatched name resolves to a type and there is exactly one
            // argument; real functions were already matched above.
            if args.len() == 1 && crate::conversions::type_name_to_data_type(other).is_some() {
                return crate::eval::cast::cast_value(
                    args[0].clone().into_owned(),
                    spg_sql::ast::CastTarget::Named(other.to_string()),
                );
            }
            // v7.39 (read01 round 61) — a USER-DEFINED function. `CREATE
            // FUNCTION` has stored one since v7.12.4, but only TRIGGERS ever
            // invoked it: calling `f1(1)` from an expression answered "unknown
            // function". The scalar call surface `ReturnTarget::Expr`'s own doc
            // comment promised ("reserved for the scalar UDF surface") is here.
            //
            // It lives in eval, not the engine, because `EvalContext` already
            // carries the catalog — so a body that calls another function
            // recurses through this very path, and a per-row call
            // (`SELECT f1(a) FROM t`) works with no engine round-trip.
            if let Some(cat) = ctx.catalog
                && let Some(def) = resolve_overload(cat, other, args)?
            {
                // v7.39 (read01 round 61) — EXECUTE. PG grants it to PUBLIC by
                // default, so this only ever bites after a REVOKE … FROM PUBLIC.
                let role = current_role_from_ctx(ctx);
                let roles = ctx.users.map_or_else(
                    || {
                        let mut s = alloc::collections::BTreeSet::new();
                        s.insert(role.clone());
                        s
                    },
                    |u| u.effective_roles(&role),
                );
                let superuser = role.eq_ignore_ascii_case(crate::session::LOGIN_ROLE)
                    || role.eq_ignore_ascii_case(crate::session::BOOTSTRAP_ROLE)
                    || ctx
                        .users
                        .and_then(|u| u.get(&role))
                        .is_some_and(|r| r.superuser);
                if !superuser
                    && crate::acl::function_privs(def, &roles) & spg_storage::priv_bits::EXECUTE
                        == 0
                {
                    return Err(EvalError::TypeMismatch {
                        detail: format!("permission denied for function {}", def.name),
                    });
                }
                return call_user_function(def, args, ctx);
            }
            // v7.39 (round 704) — a WINDOW function called without OVER.
            // These names exist — `pg_proc` lists them all with prokind
            // `w` — so answering `function lag(integer) does not exist`
            // sent the caller to check spelling and extensions for a
            // function SPG has. PG's sentence names the actual mistake.
            // The set is the `"w"` rows of `system_catalog`'s pg_proc
            // seed, spelled here because this crate half is no_std-shaped
            // and the list is closed (PG's own is, too).
            if matches!(
                other,
                "row_number"
                    | "rank"
                    | "dense_rank"
                    | "percent_rank"
                    | "cume_dist"
                    | "ntile"
                    | "lag"
                    | "lead"
                    | "first_value"
                    | "last_value"
                    | "nth_value"
            ) {
                return Err(EvalError::TypeMismatch {
                    detail: format!("window function {other} requires an OVER clause"),
                });
            }
            // v7.39 (round 254) — PG names the call SIGNATURE, not just the
            // function: `function nosuchfn(integer) does not exist` (42883).
            // An argument whose type SPG cannot name (an untyped literal)
            // reports PG's `unknown`, the same placeholder PG uses.
            let sig: alloc::vec::Vec<alloc::string::String> = args
                .iter()
                .map(|a| {
                    a.data_type().map_or_else(
                        || alloc::string::String::from("unknown"),
                        crate::conversions::pg_type_name_for_error,
                    )
                })
                .collect();
            Err(EvalError::TypeMismatch {
                detail: format!("function {other}({}) does not exist", sig.join(", ")),
            })
        }
    }
}

/// v7.39 (read01 round 62) — pick the OVERLOAD a call means. PG keys a function
/// by name + argument types; SPG used to key by name alone, so a second
/// `CREATE FUNCTION f(text)` was an "already exists" error, and — worse — a call
/// to `f('hi')` silently ran `f(int)` and answered `int:hi`.
///
/// The rule: among the overloads of that name with the right arity, an exact
/// argument-type match wins. If there is exactly one candidate of that arity it
/// is taken (PG would coerce the arguments to fit, and this is where SPG's
/// implicit coercion happens too). Otherwise the call names no function that
/// exists, and says so.
fn resolve_overload<'c>(
    cat: &'c spg_storage::Catalog,
    name: &str,
    args: &[Value<'_>],
) -> Result<Option<&'c spg_storage::FunctionDef>, EvalError> {
    let all = cat.functions_named(name);
    if all.is_empty() {
        return Ok(None);
    }
    let by_arity: Vec<&spg_storage::FunctionDef> = all
        .iter()
        .copied()
        .filter(|f| spg_storage::function_arg_types(&f.args_repr).len() == args.len())
        .collect();
    if by_arity.len() == 1 {
        return Ok(Some(by_arity[0]));
    }
    if !by_arity.is_empty() {
        // An exact type match decides between same-arity overloads.
        for f in &by_arity {
            let declared = spg_storage::function_arg_types(&f.args_repr);
            let exact = declared.iter().zip(args).all(|(d, v)| {
                crate::conversions::type_name_to_data_type(d)
                    .is_some_and(|dt| v.data_type() == Some(dt))
            });
            if exact {
                return Ok(Some(f));
            }
        }
    }
    // No overload of that name accepts these arguments — PG's wording.
    let sig: Vec<&str> = args
        .iter()
        .map(|v| {
            v.data_type()
                .and_then(crate::eval::pg_typeof_name_for_datatype)
                .unwrap_or("unknown")
        })
        .collect();
    Err(EvalError::TypeMismatch {
        detail: format!("function {}({}) does not exist", name, sig.join(", ")),
    })
}

/// The maximum depth of nested user-function calls. A function that calls
/// itself is a stack overflow, which an embed host cannot catch — so it is
/// bounded, and reported as an error the caller can see.
const MAX_FN_DEPTH: u16 = 64;

/// v7.39 (read01 round 61) — the argument NAMES of a stored function, out of
/// its `args_repr` (`"(x INT, y TEXT)"`). The body refers to them as if they
/// were columns, which is exactly how they are bound below.
fn user_fn_arg_names(args_repr: &str) -> Vec<String> {
    let inner = args_repr
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')');
    if inner.trim().is_empty() {
        return Vec::new();
    }
    inner
        .split(',')
        .map(|part| {
            let p = part.trim();
            // `OUT x INT` / `x INT` / `INT` (unnamed).
            let mut words = p.split_whitespace().peekable();
            let first = words.next().unwrap_or("");
            let first = if first.eq_ignore_ascii_case("OUT") || first.eq_ignore_ascii_case("INOUT")
            {
                words.next().unwrap_or("")
            } else {
                first
            };
            // A single word is a bare TYPE, not a name.
            if words.peek().is_none() {
                String::new()
            } else {
                first.to_string()
            }
        })
        .collect()
}

/// Call a user-defined function: bind the arguments as if they were the columns
/// of a one-row table, evaluate the body against them, and coerce the result to
/// the declared return type.
///
/// `LANGUAGE sql` bodies are a single expression (`SELECT x + 1`); `plpgsql`
/// bodies are a block whose only statement is `RETURN <expr>`. Anything richer
/// (a body with its own FROM, a multi-statement plpgsql block) is an honest
/// error naming what is unsupported — never a silently wrong answer.
fn call_user_function<'v>(
    def: &spg_storage::FunctionDef,
    args: &[Value<'v>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    if ctx.fn_depth >= MAX_FN_DEPTH {
        return Err(EvalError::TypeMismatch {
            detail: format!(
                "function {:?} exceeded the maximum call depth of {MAX_FN_DEPTH}",
                def.name
            ),
        });
    }
    let names = user_fn_arg_names(&def.args_repr);
    if names.len() != args.len() {
        // PG reports an arity mismatch as "no such function with THIS
        // signature", naming the types it was called with.
        let sig: Vec<&str> = args
            .iter()
            .map(|v| {
                v.data_type()
                    .and_then(crate::eval::pg_typeof_name_for_datatype)
                    .unwrap_or("unknown")
            })
            .collect();
        return Err(EvalError::TypeMismatch {
            detail: format!("function {}({}) does not exist", def.name, sig.join(", ")),
        });
    }
    // v7.39 (round 322, V46) — `STRICT` / `RETURNS NULL ON NULL INPUT`:
    // a call with any NULL argument is NULL, and the body never runs.
    // Measured on PG 18.4 — a strict `f(a int)` whose body is
    // `SELECT coalesce(a,-1)` answers NULL for `f(NULL)`, not -1.
    if def.strict && args.iter().any(|v| matches!(v, Value::Null)) {
        return Ok(Value::Null);
    }
    // The arguments become the columns of a synthetic one-row table, so the
    // body's `x` resolves through the ordinary column path.
    let owned: Vec<Value<'static>> = args.iter().map(|v| v.clone().into_owned()).collect();
    let columns: Vec<spg_storage::ColumnSchema> = names
        .iter()
        .zip(&owned)
        .map(|(n, v)| {
            spg_storage::ColumnSchema::new(
                n.clone(),
                v.data_type().unwrap_or(spg_storage::DataType::Text),
                true,
            )
        })
        .collect();
    let row = spg_storage::Row::new(owned);

    // v7.39 (read01 round 63) — a body with its own FROM is a QUERY, not an
    // expression: it runs through the real executor, with the arguments
    // substituted in as literals. Reading the catalog's rows from here would
    // bypass the visibility filter and hand back dead rows under MVCC.
    // v7.39 (read01 round 64) — a plpgsql body is a PROGRAM: locals, IF, loops,
    // SELECT … INTO, EXCEPTION. It runs on the interpreter the DO block and
    // triggers already use. The single-`RETURN <expr>` shape stays on the pure
    // expression path below (no interpreter, no engine needed).
    if def.language.eq_ignore_ascii_case("plpgsql") && !plpgsql_is_single_return(def) {
        let Some(engine) = ctx.engine else {
            return Err(EvalError::TypeMismatch {
                detail: format!(
                    "function {:?}: a multi-statement plpgsql body needs the engine \
                     (this context has none)",
                    def.name
                ),
            });
        };
        return engine.call_plpgsql_scalar_fn(def, &names, &row);
    }
    if let Some(stmt) = user_fn_body_query(def)? {
        let Some(engine) = ctx.engine else {
            return Err(EvalError::TypeMismatch {
                detail: format!(
                    "function {:?}: a body with its own FROM needs the engine \
                     (this context has none)",
                    def.name
                ),
            });
        };
        return engine.run_user_fn_query(def, &stmt, &names, &row, ctx.fn_depth + 1);
    }

    let body_expr = user_fn_body_expr(def)?;

    let mut child = EvalContext::new(&columns, None);
    child.params = ctx.params;
    child.catalog = ctx.catalog;
    // v7.39 (round 334, V55) — inside a SECURITY DEFINER body PG reports
    // the function's OWNER as `current_user` (session_user stays the
    // login). Swap the role the GUC map answers with, for the body only.
    let definer_gucs;
    child.session_gucs = match (def.security_definer, def.owner.as_deref(), ctx.session_gucs) {
        (true, Some(owner), Some(gucs)) => {
            let mut m = gucs.clone();
            m.insert(
                alloc::string::String::from(crate::session::CURRENT_ROLE_KEY),
                alloc::string::String::from(owner),
            );
            definer_gucs = m;
            Some(&definer_gucs)
        }
        _ => ctx.session_gucs,
    };
    child.users = ctx.users;
    child.render_style = ctx.render_style;
    child.tz_offset_fn = ctx.tz_offset_fn;
    child.tz_localize_fn = ctx.tz_localize_fn;
    child.tz_abbrev_fn = ctx.tz_abbrev_fn;
    child.fn_depth = ctx.fn_depth + 1;
    child.engine = ctx.engine;

    // v7.39 (round 335, V61) — a body expression may contain a scalar
    // subquery (`RETURN (SELECT count(*) FROM t)`, `RETURN a + (SELECT …)`).
    // The row evaluator cannot run one — it answered "subquery reached row
    // eval — engine resolver bug", an internal message — so route through
    // the engine's subquery-aware evaluator when there is one to route to.
    let out = if crate::subquery::expr_has_subquery(&body_expr) {
        let Some(engine) = ctx.engine else {
            return Err(EvalError::TypeMismatch {
                detail: format!(
                    "function {:?}: a body with a subquery needs the engine \
                     (this context has none)",
                    def.name
                ),
            });
        };
        engine
            .eval_expr_with_correlated(&body_expr, &row, &child, crate::CancelToken::none(), None)
            .map_err(|e| EvalError::TypeMismatch {
                detail: format!("function {:?}: {e}", def.name),
            })?
    } else {
        crate::eval::eval_expr(&body_expr, &row, &child)?
    };
    // PG coerces the body's value to the DECLARED return type: a function
    // `RETURNS text` whose body yields an int returns text.
    let declared = def.returns.trim();
    if declared.eq_ignore_ascii_case("VOID") {
        return Ok(Value::Null);
    }
    crate::eval::cast::cast_value(
        out.into_owned(),
        crate::eval::declared_return_cast_target(declared),
    )
    .or_else(|_| Ok(Value::Null))
}

/// v7.39 (read01 round 64) — is this plpgsql body just `BEGIN RETURN <expr>; END`?
/// That shape needs no interpreter and no engine, so it stays on the pure
/// expression path — which is also what lets it work in a bare context.
fn plpgsql_is_single_return(def: &spg_storage::FunctionDef) -> bool {
    let Ok(block) = spg_sql::parse_function_body(def.body.trim()) else {
        return false;
    };
    block.declarations.is_empty()
        && block.exception_handlers.is_empty()
        && block.statements.len() == 1
        && matches!(
            &block.statements[0].kind,
            spg_sql::ast::PlPgSqlStmtKind::Return(spg_sql::ast::ReturnTarget::Expr(_))
        )
}

/// v7.39 (read01 round 63) — the body as a QUERY, when it has its own FROM.
/// `None` for the single-expression shape, which stays on the pure-eval path.
fn user_fn_body_query(
    def: &spg_storage::FunctionDef,
) -> Result<Option<spg_sql::ast::SelectStatement>, EvalError> {
    if !def.language.eq_ignore_ascii_case("sql") {
        return Ok(None);
    }
    let body = def.body.trim().trim_end_matches(';');
    let Ok(spg_sql::ast::Statement::Select(s)) = spg_sql::parser::parse_statement(body) else {
        return Ok(None);
    };
    if s.from.is_none() {
        return Ok(None);
    }
    Ok(Some(s))
}

/// The single expression a user function's body evaluates to.
fn user_fn_body_expr(def: &spg_storage::FunctionDef) -> Result<Expr, EvalError> {
    let body = def.body.trim();
    let unsupported = |detail: &str| EvalError::TypeMismatch {
        detail: format!("function {:?}: {detail}", def.name),
    };
    if def.language.eq_ignore_ascii_case("sql") {
        let stmt = spg_sql::parser::parse_statement(body.trim_end_matches(';')).map_err(|e| {
            EvalError::TypeMismatch {
                detail: format!("function {:?} body does not parse: {e}", def.name),
            }
        })?;
        let spg_sql::ast::Statement::Select(s) = stmt else {
            return Err(unsupported("a LANGUAGE sql body must be a SELECT"));
        };
        if s.items.len() != 1 {
            return Err(unsupported(
                "a LANGUAGE sql body must select exactly one value",
            ));
        }
        let spg_sql::ast::SelectItem::Expr { expr, .. } = &s.items[0] else {
            return Err(unsupported(
                "a LANGUAGE sql body must select a value, not `*`",
            ));
        };
        return Ok(expr.clone());
    }
    if def.language.eq_ignore_ascii_case("plpgsql") {
        let block = spg_sql::parse_function_body(body).map_err(|e| EvalError::TypeMismatch {
            detail: format!("function {:?} body does not parse: {e}", def.name),
        })?;
        if !block.declarations.is_empty() {
            return Err(unsupported(
                "a plpgsql body with DECLARE is not supported in a scalar call yet",
            ));
        }
        if block.statements.len() == 1
            && let spg_sql::ast::PlPgSqlStmtKind::Return(spg_sql::ast::ReturnTarget::Expr(e)) =
                &block.statements[0].kind
        {
            return Ok(e.clone());
        }
        return Err(unsupported(
            "a scalar plpgsql call supports a body of a single `RETURN <expr>;` so far",
        ));
    }
    Err(unsupported(&format!(
        "LANGUAGE {} is not invocable",
        def.language
    )))
}

// v7.38 P0 元机制 A — SQL-facing handles for the injection_points
// framework. Tests call these via `SELECT spg_injection_attach(...)` /
// `_wakeup` / `_detach`. With the `injection-points` feature OFF
// (release builds) all three return an error so a production SPG
// can't be coerced into deadlocking via SQL.

/// v7.38 (read01 P6.32) — Windows-1252 high range (0x80–0x9F). It matches
/// LATIN1 everywhere else; only these 32 bytes remap (five are undefined,
/// stored as 0). Used by convert_to / convert_from for the WIN1252 encoding.
const WIN1252_HIGH: [u32; 32] = [
    0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039,
    0x0152, 0, 0x017D, 0, 0, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC,
    0x2122, 0x0161, 0x203A, 0x0153, 0, 0x017E, 0x0178,
];

fn win1252_byte_to_char(b: u8) -> Option<char> {
    if (0x80..=0x9F).contains(&b) {
        let cp = WIN1252_HIGH[(b - 0x80) as usize];
        if cp == 0 { None } else { char::from_u32(cp) }
    } else {
        Some(b as char) // 0x00–0x7F and 0xA0–0xFF are identity, as in LATIN1.
    }
}

fn win1252_char_to_byte(ch: char) -> Option<u8> {
    let cp = ch as u32;
    if cp <= 0x7F || (0xA0..=0xFF).contains(&cp) {
        Some(cp as u8)
    } else {
        WIN1252_HIGH
            .iter()
            .position(|&c| c != 0 && c == cp)
            .map(|i| 0x80 + i as u8)
    }
}

/// v7.39 (read01 round 50) — the relation name behind an `obj_description` /
/// `col_description` first argument. A `::regclass` cast yields
/// `Value::RegClass(oid, name)`; a bare text literal (PG coerces it through
/// regclass_in) is accepted too.
fn regclass_name_of(v: &Value<'_>) -> Option<alloc::string::String> {
    match v {
        Value::RegClass(_, name) => Some(name.to_string()),
        Value::Text(s) => Some(s.to_string()),
        _ => None,
    }
}

/// v7.38 (read01 P6.32) — is `enc` a name for Windows-1252?
fn is_win1252(enc_up: &str) -> bool {
    matches!(enc_up, "WIN1252" | "CP1252" | "WINDOWS-1252")
}

/// v7.39 (read01 round 42, mbutils.c) — decode bytes in server encoding
/// `enc` into SPG's UTF-8 text, sharing the single-byte tables that back
/// `convert_from`. The composable half of the 3-arg `convert()`.
fn decode_bytes_to_utf8(b: &[u8], enc: &str) -> Result<alloc::string::String, EvalError> {
    let enc_up = enc.to_ascii_uppercase();
    let table = super::encodings::encoding_table(&enc_up)
        .or_else(|| super::encodings::encoding_table(&enc_up.replace('-', "")));
    if !matches!(enc_up.as_str(), "UTF8" | "UTF-8" | "SQL_ASCII")
        && !is_win1252(&enc_up)
        && table.is_none()
    {
        return Err(EvalError::TypeMismatch {
            detail: alloc::format!(
                "convert(): unsupported source encoding {enc:?} — SPG stores UTF-8 only; \
                 use UTF8 / SQL_ASCII / LATIN1 / LATIN2 / LATIN9 / KOI8R / KOI8U / WIN1250-1254"
            ),
        });
    }
    if let Some(t) = table {
        super::encodings::single_byte_to_utf8(b, t, &enc_up)
    } else if is_win1252(&enc_up) {
        let mut out = alloc::string::String::with_capacity(b.len());
        for &byte in b.iter() {
            match win1252_byte_to_char(byte) {
                Some(c) => out.push(c),
                None => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "convert(): byte {byte:#04x} is not defined in encoding WIN1252"
                        ),
                    });
                }
            }
        }
        Ok(out)
    } else {
        match core::str::from_utf8(b) {
            Ok(v) => Ok(alloc::string::String::from(v)),
            Err(e) => Err(EvalError::TypeMismatch {
                detail: alloc::format!("convert(): input is not valid UTF-8: {e}"),
            }),
        }
    }
}

/// v7.39 (read01 round 42, mbutils.c) — encode SPG's UTF-8 text into
/// server encoding `enc`, sharing the tables that back `convert_to`.
fn encode_utf8_to_bytes(s: &str, enc: &str) -> Result<alloc::vec::Vec<u8>, EvalError> {
    let enc_up = enc.to_ascii_uppercase();
    let table = super::encodings::encoding_table(&enc_up)
        .or_else(|| super::encodings::encoding_table(&enc_up.replace('-', "")));
    if !matches!(enc_up.as_str(), "UTF8" | "UTF-8" | "SQL_ASCII")
        && !is_win1252(&enc_up)
        && table.is_none()
    {
        return Err(EvalError::TypeMismatch {
            detail: alloc::format!(
                "convert(): unsupported destination encoding {enc:?} — SPG stores UTF-8 only; \
                 use UTF8 / SQL_ASCII / LATIN1 / LATIN2 / LATIN9 / KOI8R / KOI8U / WIN1250-1254"
            ),
        });
    }
    if let Some(t) = table {
        super::encodings::utf8_to_single_byte(s, t, &enc_up)
    } else if is_win1252(&enc_up) {
        let mut out = alloc::vec::Vec::with_capacity(s.len());
        for ch in s.chars() {
            match win1252_char_to_byte(ch) {
                Some(byte) => out.push(byte),
                None => {
                    return Err(EvalError::TypeMismatch {
                        detail: alloc::format!(
                            "convert(): character {ch:?} has no equivalent in encoding WIN1252"
                        ),
                    });
                }
            }
        }
        Ok(out)
    } else {
        Ok(s.as_bytes().to_vec())
    }
}

fn expect_text_arg<'a>(
    args: &'a [Value<'_>],
    idx: usize,
    fn_name: &str,
) -> Result<&'a str, EvalError> {
    let v = args.get(idx).ok_or_else(|| EvalError::TypeMismatch {
        detail: format!("{fn_name} requires {} args, got {}", idx + 1, args.len()),
    })?;
    match v {
        Value::Text(s) => Ok(s.as_ref()),
        other => Err(EvalError::TypeMismatch {
            detail: format!(
                "{fn_name} argument {} must be TEXT, got {}",
                idx + 1,
                crate::conversions::pg_type_name_for_error_opt(other.data_type())
            ),
        }),
    }
}

/// v7.37.17 (17.6 siblings) — parse a datetime string against a PG
/// to_date/to_timestamp format template. Numeric field tokens
/// (YYYY/YY/MM/DD/HH24/HH12/HH/MI/SS/MS/US) consume up to their
/// width in digits; MON/MONTH match English month names
/// case-insensitively; AM/PM adjust HH12; every other template
/// char consumes one input char (separator). Returns
/// (year, month, day, hour, minute, second, microsecond).
/// v7.38 (read01 U18) — element count of a 1-D array value, across every
/// array element type SPG models. Returns `None` for non-array values.
/// PG `array_position` / `array_positions` element match: IS NOT
/// DISTINCT FROM between an array element and the search value. A NULL
/// element matches only a NULL search value; otherwise the scalar `=`
/// dispatch (`apply_binary`) decides, so cross-width numerics and every
/// scalar element type compare exactly as the `=` operator would.
fn array_search_match(elem: &Value, needle: &Value) -> Result<bool, EvalError> {
    match (matches!(elem, Value::Null), matches!(needle, Value::Null)) {
        (true, true) => Ok(true),
        (true, false) | (false, true) => Ok(false),
        (false, false) => match apply_binary(
            BinOp::Eq,
            elem.clone().into_owned(),
            needle.clone().into_owned(),
        )? {
            Value::Bool(b) => Ok(b),
            Value::Null => Ok(false),
            other => Err(EvalError::TypeMismatch {
                detail: format!(
                    "array element comparison didn't return Bool: {}",
                    crate::conversions::pg_type_name_for_error_opt(other.data_type())
                ),
            }),
        },
    }
}

/// PG `adjust_partial_year_to_2020` (formatting.c): map a partial
/// (< 4-digit) year field toward the 1970-2069 window. Two-digit years
/// pivot at 70 ('70' → 1970, '69' → 2069); three-digit years fold via
/// the same downstream ranges ('970' → 1970).
fn adjust_partial_year_to_2020(year: i32) -> i32 {
    if year < 70 {
        year + 2000
    } else if year < 100 {
        year + 1900
    } else if year < 520 {
        year + 2000
    } else if year < 1000 {
        year + 1000
    } else {
        year
    }
}

#[allow(clippy::type_complexity)]
/// v7.39 (read01 formatting.c) — parse a standard-form Roman numeral
/// (case-insensitive) into 1..=3999, or None when invalid. The validation
/// mirrors PG's observable rules: at most 15 chars; I/X/C/M repeat at most
/// 3 times; V/L/D never repeat and never precede a larger numeral; only
/// IV/IX/XL/XC/CD/CM subtract, a subtraction can't follow a repeat, and
/// nothing >= the subtracted numeral may appear after it.
fn roman_numeral_to_int(input: &str) -> Option<i32> {
    fn val(c: char) -> i32 {
        match c {
            'I' => 1,
            'V' => 5,
            'X' => 10,
            'L' => 50,
            'C' => 100,
            'D' => 500,
            'M' => 1000,
            _ => 0,
        }
    }
    fn valid_sub(curr: char, next: char) -> bool {
        matches!(
            (curr, next),
            ('I', 'V') | ('I', 'X') | ('X', 'L') | ('X', 'C') | ('C', 'D') | ('C', 'M')
        )
    }
    let chars: alloc::vec::Vec<char> = input.chars().map(|c| c.to_ascii_uppercase()).collect();
    if chars.is_empty() || chars.len() > 15 || chars.iter().any(|&c| val(c) == 0) {
        return None;
    }
    let mut result = 0i32;
    let mut repeat = 1;
    let (mut v_seen, mut l_seen, mut d_seen) = (false, false, false);
    let mut last_subtracted = 0i32;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let v = val(c);
        if last_subtracted != 0 && v >= last_subtracted {
            return None;
        }
        if (v_seen && v >= 5) || (l_seen && v >= 50) || (d_seen && v >= 500) {
            return None;
        }
        match c {
            'V' => v_seen = true,
            'L' => l_seen = true,
            'D' => d_seen = true,
            _ => {}
        }
        if i + 1 < chars.len() {
            let n = chars[i + 1];
            let nv = val(n);
            if v < nv {
                if !valid_sub(c, n) || repeat > 1 {
                    return None;
                }
                if (v_seen && nv >= 5) || (l_seen && nv >= 50) || (d_seen && nv >= 500) {
                    return None;
                }
                match n {
                    'V' => v_seen = true,
                    'L' => l_seen = true,
                    'D' => d_seen = true,
                    _ => {}
                }
                result += nv - v;
                last_subtracted = v;
                repeat = 1;
                i += 2;
                continue;
            }
            if c == n {
                repeat += 1;
                if repeat > 3 {
                    return None;
                }
            } else {
                repeat = 1;
            }
        }
        result += v;
        i += 1;
    }
    Some(result)
}

fn parse_by_format(input: &str, fmt: &str) -> Result<(i32, u32, u32, u32, u32, u32, u32), String> {
    const MONTHS: [&str; 12] = [
        "JANUARY",
        "FEBRUARY",
        "MARCH",
        "APRIL",
        "MAY",
        "JUNE",
        "JULY",
        "AUGUST",
        "SEPTEMBER",
        "OCTOBER",
        "NOVEMBER",
        "DECEMBER",
    ];
    // PG's ZERO_tm leaves the year at 0 (astronomical), which is 1 BC —
    // a format with no year field yields 0001-01-01 ... BC.
    let mut year: i32 = 0;
    // Deferred year resolution: (raw value, format-token digit width). A
    // partial (< 4-digit) field gets PG's adjust_partial_year_to_2020
    // pivot; a `CC` century token, when present, overrides the high
    // digits. Resolved after the parse loop so DDD sees the final year.
    let mut year_token: Option<(i32, u8)> = None;
    let mut century: Option<i32> = None;
    let mut month: u32 = 1;
    let mut day: u32 = 1;
    let mut hour: u32 = 0;
    let mut minute: u32 = 0;
    let mut second: u32 = 0;
    let mut micros: u32 = 0;
    let mut pm_shift = false;
    let mut is_hh12 = false;
    // v7.37 — `DDD` day-of-year, resolved to month/day after the loop (the
    // year may appear after DDD in the format).
    let mut doy: Option<u32> = None;
    // v7.39 (read01 formatting.c) — ISO week-date fields (IYYY/IW/ID):
    // resolved post-loop; a missing ID leaves the date at the ISO week's
    // Monday (PG). `julian` is the J token (Julian day number), which
    // supplies the whole date.
    let mut iso_week: Option<u32> = None;
    let mut iso_day: Option<u32> = None;
    let mut julian: Option<i64> = None;

    let fmt_bytes: alloc::vec::Vec<char> = fmt.chars().collect();
    let in_bytes: alloc::vec::Vec<char> = input.chars().collect();
    let mut fi = 0usize;
    let mut ii = 0usize;

    fn starts_with_ci(hay: &[char], pos: usize, needle: &str) -> bool {
        needle
            .chars()
            .enumerate()
            .all(|(k, c)| hay.get(pos + k).is_some_and(|h| h.eq_ignore_ascii_case(&c)))
    }
    fn take_digits(input: &[char], pos: &mut usize, max: usize) -> Option<u64> {
        // v7.39 (round 246) — PG's non-FX parsing is whitespace-elastic:
        // a numeric field skips any leading blanks in the input
        // (`to_date('  05  03 2024','DD MM YYYY')` works).
        while *pos < input.len() && input[*pos].is_whitespace() {
            *pos += 1;
        }
        let start = *pos;
        let mut val: u64 = 0;
        while *pos < input.len() && *pos - start < max {
            match input[*pos].to_digit(10) {
                Some(d) => {
                    val = val * 10 + u64::from(d);
                    *pos += 1;
                }
                None => break,
            }
        }
        if *pos == start { None } else { Some(val) }
    }

    while fi < fmt_bytes.len() {
        // Longest-token-first matching.
        if starts_with_ci(&fmt_bytes, fi, "IYYY") {
            let v = take_digits(&in_bytes, &mut ii, 4)
                .ok_or_else(|| alloc::format!("expected ISO year digits at position {ii}"))?;
            year_token = Some((v as i32, 4));
            fi += 4;
        } else if starts_with_ci(&fmt_bytes, fi, "IW") {
            let v = take_digits(&in_bytes, &mut ii, 2)
                .ok_or_else(|| alloc::format!("expected ISO week digits at position {ii}"))?;
            iso_week = Some(v as u32);
            fi += 2;
        } else if starts_with_ci(&fmt_bytes, fi, "ID") {
            let v = take_digits(&in_bytes, &mut ii, 1)
                .ok_or_else(|| alloc::format!("expected ISO day digits at position {ii}"))?;
            iso_day = Some(v as u32);
            fi += 2;
        } else if starts_with_ci(&fmt_bytes, fi, "RM") {
            // Roman-numeral month; the table is longest-first so VIII
            // beats V (PG's reversed rm_months array).
            const RM: [&str; 12] = [
                "XII", "XI", "X", "IX", "VIII", "VII", "VI", "V", "IV", "III", "II", "I",
            ];
            let m = RM
                .iter()
                .position(|r| starts_with_ci(&in_bytes, ii, r))
                .ok_or_else(|| alloc::format!("unrecognized roman month at position {ii}"))?;
            month = 12 - m as u32;
            ii += RM[m].len();
            fi += 2;
        } else if starts_with_ci(&fmt_bytes, fi, "J") {
            let v = take_digits(&in_bytes, &mut ii, 7)
                .ok_or_else(|| alloc::format!("expected Julian day digits at position {ii}"))?;
            julian = Some(v as i64);
            fi += 1;
        } else if starts_with_ci(&fmt_bytes, fi, "YYYY") {
            let v = take_digits(&in_bytes, &mut ii, 4)
                .ok_or_else(|| alloc::format!("expected year digits at position {ii}"))?;
            year_token = Some((v as i32, 4));
            fi += 4;
        } else if starts_with_ci(&fmt_bytes, fi, "YYY") {
            let v = take_digits(&in_bytes, &mut ii, 3)
                .ok_or_else(|| alloc::format!("expected year digits at position {ii}"))?;
            year_token = Some((v as i32, 3));
            fi += 3;
        } else if starts_with_ci(&fmt_bytes, fi, "YY") {
            let v = take_digits(&in_bytes, &mut ii, 2)
                .ok_or_else(|| alloc::format!("expected year digits at position {ii}"))?;
            year_token = Some((v as i32, 2));
            fi += 2;
        } else if starts_with_ci(&fmt_bytes, fi, "CC") {
            // Century token. Resolved after the loop: `CC` alone gives the
            // first year of that century ((cc-1)*100+1); combined with a
            // 1-2 digit year it supplies the high digits.
            let v = take_digits(&in_bytes, &mut ii, 2)
                .ok_or_else(|| alloc::format!("expected century digits at position {ii}"))?;
            century = Some(v as i32);
            fi += 2;
        } else if starts_with_ci(&fmt_bytes, fi, "MONTH") {
            let rest: alloc::string::String =
                in_bytes[ii..].iter().collect::<alloc::string::String>();
            let upper = rest.to_ascii_uppercase();
            let m = MONTHS
                .iter()
                .position(|name| upper.starts_with(name))
                .ok_or_else(|| alloc::format!("unrecognized month name at position {ii}"))?;
            month = m as u32 + 1;
            ii += MONTHS[m].len();
            fi += 5;
        } else if starts_with_ci(&fmt_bytes, fi, "MON") {
            let rest: alloc::string::String = in_bytes[ii..].iter().take(3).collect();
            let upper = rest.to_ascii_uppercase();
            let m = MONTHS
                .iter()
                .position(|name| name.starts_with(&upper))
                .ok_or_else(|| alloc::format!("unrecognized month abbrev at position {ii}"))?;
            month = m as u32 + 1;
            ii += 3;
            fi += 3;
        } else if starts_with_ci(&fmt_bytes, fi, "MM") {
            let v = take_digits(&in_bytes, &mut ii, 2)
                .ok_or_else(|| alloc::format!("expected month digits at position {ii}"))?;
            month = v as u32;
            fi += 2;
        } else if starts_with_ci(&fmt_bytes, fi, "DDD") {
            // Day of year (1-366); resolved to month/day post-loop. Must
            // precede the `DD` arm which shares the prefix.
            let v = take_digits(&in_bytes, &mut ii, 3)
                .ok_or_else(|| alloc::format!("expected day-of-year digits at position {ii}"))?;
            doy = Some(v as u32);
            fi += 3;
        } else if starts_with_ci(&fmt_bytes, fi, "WW") {
            // v7.38 (read01 sweep) — week of year (1-53). PG's WW: week 1
            // starts on Jan 1 and every week is 7 days, so the week's first
            // day is day-of-year (W-1)*7 + 1. Resolved to month/day post-loop
            // via the same `doy` path as DDD.
            let v = take_digits(&in_bytes, &mut ii, 2)
                .ok_or_else(|| alloc::format!("expected week digits at position {ii}"))?;
            doy = Some((v as u32).saturating_sub(1) * 7 + 1);
            fi += 2;
        } else if starts_with_ci(&fmt_bytes, fi, "DD") {
            let v = take_digits(&in_bytes, &mut ii, 2)
                .ok_or_else(|| alloc::format!("expected day digits at position {ii}"))?;
            day = v as u32;
            fi += 2;
        } else if starts_with_ci(&fmt_bytes, fi, "HH24") {
            let v = take_digits(&in_bytes, &mut ii, 2)
                .ok_or_else(|| alloc::format!("expected hour digits at position {ii}"))?;
            hour = v as u32;
            fi += 4;
        } else if starts_with_ci(&fmt_bytes, fi, "HH12") || starts_with_ci(&fmt_bytes, fi, "HH") {
            let width = if starts_with_ci(&fmt_bytes, fi, "HH12") {
                4
            } else {
                2
            };
            let v = take_digits(&in_bytes, &mut ii, 2)
                .ok_or_else(|| alloc::format!("expected hour digits at position {ii}"))?;
            hour = v as u32;
            is_hh12 = true;
            fi += width;
        } else if starts_with_ci(&fmt_bytes, fi, "MI") {
            let v = take_digits(&in_bytes, &mut ii, 2)
                .ok_or_else(|| alloc::format!("expected minute digits at position {ii}"))?;
            minute = v as u32;
            fi += 2;
        } else if starts_with_ci(&fmt_bytes, fi, "SSSSS") || starts_with_ci(&fmt_bytes, fi, "SSSS")
        {
            // Seconds past midnight (0..86399).
            let width = if starts_with_ci(&fmt_bytes, fi, "SSSSS") {
                5
            } else {
                4
            };
            let v = take_digits(&in_bytes, &mut ii, 5)
                .ok_or_else(|| alloc::format!("expected seconds digits at position {ii}"))?;
            let v = v as u32;
            hour = v / 3600;
            minute = (v / 60) % 60;
            second = v % 60;
            fi += width;
        } else if starts_with_ci(&fmt_bytes, fi, "SS") {
            let v = take_digits(&in_bytes, &mut ii, 2)
                .ok_or_else(|| alloc::format!("expected second digits at position {ii}"))?;
            second = v as u32;
            fi += 2;
        } else if starts_with_ci(&fmt_bytes, fi, "US") {
            let v = take_digits(&in_bytes, &mut ii, 6)
                .ok_or_else(|| alloc::format!("expected microsecond digits at position {ii}"))?;
            micros = v as u32;
            fi += 2;
        } else if starts_with_ci(&fmt_bytes, fi, "MS") {
            let v = take_digits(&in_bytes, &mut ii, 3)
                .ok_or_else(|| alloc::format!("expected millisecond digits at position {ii}"))?;
            micros = v as u32 * 1000;
            fi += 2;
        } else if starts_with_ci(&fmt_bytes, fi, "A.M.") || starts_with_ci(&fmt_bytes, fi, "P.M.") {
            if starts_with_ci(&in_bytes, ii, "P.M.") {
                pm_shift = true;
            }
            ii += 4;
            fi += 4;
        } else if starts_with_ci(&fmt_bytes, fi, "AM") || starts_with_ci(&fmt_bytes, fi, "PM") {
            if starts_with_ci(&in_bytes, ii, "PM") {
                pm_shift = true;
            }
            ii += 2;
            fi += 2;
        } else {
            // Literal separator — consume one input char. A template SPACE
            // is elastic (round 246): it matches any run of input blanks,
            // including none, so doubled spaces in either side don't shift
            // the following fields.
            if fmt_bytes[fi].is_whitespace() {
                while ii < in_bytes.len() && in_bytes[ii].is_whitespace() {
                    ii += 1;
                }
            } else if ii < in_bytes.len() {
                ii += 1;
            }
            fi += 1;
        }
    }
    if is_hh12 {
        if pm_shift && hour < 12 {
            hour += 12;
        } else if !pm_shift && hour == 12 {
            hour = 0;
        }
    }
    // Resolve the year: a `CC` century token (alone, or supplying the high
    // digits for a 1-2 digit year) takes priority; otherwise a partial
    // (< 4-digit) year field is pivoted via PG's adjust_partial_year_to_2020
    // ('70' → 1970, '69' → 2069), and a 4-digit field is taken literally.
    match (century, year_token) {
        (Some(cc), Some((yy, digits))) if digits <= 2 => {
            year = (cc - 1) * 100 + yy;
        }
        (Some(cc), _) => {
            year = (cc - 1) * 100 + 1;
        }
        (None, Some((v, digits))) => {
            year = if digits >= 4 {
                v
            } else {
                adjust_partial_year_to_2020(v)
            };
        }
        (None, None) => {}
    }
    // v7.39 (read01 formatting.c) — a J (Julian day number) field supplies
    // the whole date (PG's j2date); Julian day of 1970-01-01 is 2440588.
    if let Some(j) = julian {
        let abs = i32::try_from(j - 2_440_588)
            .map_err(|_| alloc::string::String::from("Julian day out of range"))?;
        let (jy, jm, jd) = super::civil_from_days(abs);
        year = jy;
        month = jm;
        day = jd;
    }
    // v7.39 (read01 formatting.c) — resolve ISO week-date fields: the year
    // parsed above is the ISO year; Jan 4 is always in ISO week 1, whose
    // Monday anchors the week arithmetic. A missing ID stays at Monday.
    if let Some(w) = iso_week
        && julian.is_none()
    {
        if !(1..=53).contains(&w) {
            return Err(alloc::format!("ISO week {w} out of range"));
        }
        let jan4 = super::days_from_civil(year, 1, 4);
        let jan4_dow_mon0 = (i64::from(jan4) + 3).rem_euclid(7) as i32;
        let week1_monday = jan4 - jan4_dow_mon0;
        let d = iso_day.unwrap_or(1);
        if !(1..=7).contains(&d) {
            return Err(alloc::format!("ISO day {d} out of range"));
        }
        let abs = week1_monday + ((w - 1) * 7 + (d - 1)) as i32;
        let (jy, jm, jd) = super::civil_from_days(abs);
        year = jy;
        month = jm;
        day = jd;
    }
    // v7.37 — resolve DDD (day of year) to month/day now that the year is
    // known (Jan 1 + doy - 1).
    if let Some(d) = doy {
        if !(1..=366).contains(&d) {
            return Err(alloc::format!("day-of-year {d} out of range"));
        }
        let abs = super::days_from_civil(year, 1, 1) + (d as i32) - 1;
        let (_y, m, dd) = super::civil_from_days(abs);
        month = m;
        day = dd;
    }
    // v7.39 (round 246) — PG's wording quotes the ORIGINAL input string
    // (22008), and the day is checked against the resolved month's real
    // length: `to_date('2024-02-30','YYYY-MM-DD')` used to roll over
    // silently to 2024-03-01.
    let out_of_range = || alloc::format!("date/time field value out of range: \"{input}\"");
    if !(1..=12).contains(&month) {
        return Err(out_of_range());
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let month_len: u32 = match month {
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if !(1..=month_len).contains(&day) {
        return Err(out_of_range());
    }
    if hour > 23 || minute > 59 || second > 60 {
        return Err(out_of_range());
    }
    Ok((year, month, day, hour, minute, second, micros))
}

#[cfg(feature = "injection-points")]
fn spg_injection_attach(args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    if args.len() != 2 {
        return Err(EvalError::TypeMismatch {
            detail: format!(
                "spg_injection_attach takes (point_name TEXT, action TEXT), got {} args",
                args.len()
            ),
        });
    }
    let name = expect_text_arg(args, 0, "spg_injection_attach")?;
    let action_str = expect_text_arg(args, 1, "spg_injection_attach")?;
    let store = crate::testkit::injection::current().ok_or_else(|| EvalError::TypeMismatch {
        detail: "spg_injection_attach: no engine injection scope active".into(),
    })?;
    let action = crate::testkit::injection::parse_action(action_str)
        .map_err(|detail| EvalError::TypeMismatch { detail })?;
    store.attach(name.to_string(), action);
    Ok(Value::Bool(true))
}

#[cfg(feature = "injection-points")]
fn spg_injection_wakeup(args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    if args.len() != 1 {
        return Err(EvalError::TypeMismatch {
            detail: format!(
                "spg_injection_wakeup takes (point_name TEXT), got {} args",
                args.len()
            ),
        });
    }
    let name = expect_text_arg(args, 0, "spg_injection_wakeup")?;
    let store = crate::testkit::injection::current().ok_or_else(|| EvalError::TypeMismatch {
        detail: "spg_injection_wakeup: no engine injection scope active".into(),
    })?;
    store.wakeup(name);
    Ok(Value::Bool(true))
}

#[cfg(feature = "injection-points")]
fn spg_injection_detach(args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    if args.len() != 1 {
        return Err(EvalError::TypeMismatch {
            detail: format!(
                "spg_injection_detach takes (point_name TEXT), got {} args",
                args.len()
            ),
        });
    }
    let name = expect_text_arg(args, 0, "spg_injection_detach")?;
    let store = crate::testkit::injection::current().ok_or_else(|| EvalError::TypeMismatch {
        detail: "spg_injection_detach: no engine injection scope active".into(),
    })?;
    store.detach(name);
    Ok(Value::Bool(true))
}

/// r1055 — the notice tally, SQL-facing like its siblings: a test that
/// attaches `notice:` needs to READ the count through the same wire it
/// attached through.
#[cfg(feature = "injection-points")]
fn spg_injection_notice_count(args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    if args.len() != 1 {
        return Err(EvalError::TypeMismatch {
            detail: format!(
                "spg_injection_notice_count takes (point_name TEXT), got {} args",
                args.len()
            ),
        });
    }
    let name = expect_text_arg(args, 0, "spg_injection_notice_count")?;
    let store = crate::testkit::injection::current().ok_or_else(|| EvalError::TypeMismatch {
        detail: "spg_injection_notice_count: no engine injection scope active".into(),
    })?;
    let n = i64::try_from(store.notice_count(name)).unwrap_or(i64::MAX);
    Ok(Value::BigInt(n))
}

#[cfg(not(feature = "injection-points"))]
fn spg_injection_notice_count(_args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    Err(EvalError::TypeMismatch {
        detail: "spg_injection_notice_count: injection-points feature not enabled in this build"
            .into(),
    })
}

#[cfg(not(feature = "injection-points"))]
fn spg_injection_attach(_args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    Err(EvalError::TypeMismatch {
        detail: "spg_injection_attach: injection-points feature not enabled in this build".into(),
    })
}

#[cfg(not(feature = "injection-points"))]
fn spg_injection_wakeup(_args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    Err(EvalError::TypeMismatch {
        detail: "spg_injection_wakeup: injection-points feature not enabled in this build".into(),
    })
}

#[cfg(not(feature = "injection-points"))]
fn spg_injection_detach(_args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    Err(EvalError::TypeMismatch {
        detail: "spg_injection_detach: injection-points feature not enabled in this build".into(),
    })
}

/// v7.38 (T24) — the current transaction's id, allocating one if none exists.
/// PG's `txid_current()` assigns an id to a transaction that lacks one; SPG's
/// autocommit read-only statements have no writer version, so the first call
/// takes one from the same cursor the writers use and memoizes it for the rest
/// of the statement (`SELECT txid_current(), txid_current()` must agree).
fn current_or_assign_xid(ctx: &EvalContext<'_>) -> u64 {
    if let Some(v) = ctx.xact.and_then(|x| x.current) {
        return v;
    }
    if let Some(v) = ctx.assigned_xid.get() {
        return v;
    }
    let v = spg_storage::row_header::next_version();
    ctx.assigned_xid.set(Some(v));
    v
}

/// v7.39 (round 312) — read an oid-shaped argument in any integer width.
fn oid_arg(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Int(n) => Some(i64::from(*n)),
        Value::BigInt(n) => Some(*n),
        Value::SmallInt(n) => Some(i64::from(*n)),
        _ => None,
    }
}

/// 8.0.2 — the void-returning family, in ONE place.
///
/// `Value::Void` is produced by a dozen match arms spread across this
/// file, so `pg_typeof(pg_sleep(0.001))` answered `void` from the
/// value at runtime while `describe.rs` — which builds the
/// RowDescription — knew nothing and reported `text` (OID 25) where
/// PostgreSQL reports `void` (2278). Measured through psycopg with
/// binary results:
///
/// ```text
///   SELECT pg_advisory_lock(1)   PG 18.6  oid=2278   SPG 8.0.1  oid=25
///   SELECT pg_sleep(0.001)       PG 18.6  oid=2278   SPG 8.0.1  oid=25
/// ```
///
/// Writing a second list in `describe.rs` is how this repository's own
/// "one capability, two lists that drift" defects have started, so
/// there is one list and Describe asks it. The names were taken from
/// the arms that answer `Value::Void`, by ARM BOUNDARY rather than by
/// proximity — a window-based grep pulled in neighbours like
/// `pg_try_advisory_lock`, which returns bool, and `ts_rank`, which
/// does not go near this.
pub(crate) fn returns_void(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "binary_upgrade_create_empty_extension"
            | "binary_upgrade_set_missing_value"
            | "binary_upgrade_set_next_array_pg_type_oid"
            | "binary_upgrade_set_next_heap_pg_class_oid"
            | "binary_upgrade_set_next_index_pg_class_oid"
            | "binary_upgrade_set_next_pg_authid_oid"
            | "binary_upgrade_set_next_pg_enum_oid"
            | "binary_upgrade_set_next_pg_type_oid"
            | "binary_upgrade_set_next_toast_pg_class_oid"
            | "binary_upgrade_set_record_init_privs"
            | "brin_desummarize_range"
            | "pg_advisory_lock"
            | "pg_advisory_lock_shared"
            | "pg_advisory_unlock_all"
            | "pg_advisory_xact_lock"
            | "pg_advisory_xact_lock_shared"
            | "pg_extension_config_dump"
            | "pg_notify"
            | "pg_replication_origin_advance"
            | "pg_replication_origin_drop"
            | "pg_replication_origin_session_reset"
            | "pg_replication_origin_session_setup"
            | "pg_replication_origin_xact_reset"
            | "pg_replication_origin_xact_setup"
            | "pg_sleep"
            | "pg_sleep_for"
            | "pg_sleep_until"
            | "pg_stat_clear_snapshot"
            | "pg_stat_force_next_flush"
            | "pg_stat_reset"
            | "pg_stat_reset_replication_slot"
            | "pg_stat_reset_shared"
            | "pg_stat_reset_single_function_counters"
            | "pg_stat_reset_single_table_counters"
            | "pg_stat_reset_slru"
            | "pg_stat_reset_subscription_stats"
            | "pg_wal_replay_pause"
            | "pg_wal_replay_resume"
            | "pg_xlog_replay_pause"
            | "pg_xlog_replay_resume"
            | "setseed"
    )
}

/// 9.0.2 (C9) — the relation a description function's first argument
/// names, as an OID: a regclass carries it, a number is it, and a name is
/// resolved the way `::regclass` resolves one.
fn relation_oid_of_arg(cat: &spg_storage::Catalog, v: &Value) -> Option<i64> {
    match v {
        Value::RegClass(oid, _) => Some(*oid),
        Value::Int(n) => Some(i64::from(*n)),
        Value::BigInt(n) => Some(*n),
        Value::Text(s) => crate::eval::regclass_oid_for(
            cat,
            &spg_sql::namespace::key_from_text(s),
            s.contains('.'),
        ),
        _ => None,
    }
}

/// The `pg_description` text for `(objoid, classoid, objsubid)`, or NULL.
fn description_of(
    cat: &spg_storage::Catalog,
    oid: i64,
    classoid: i64,
    subid: i32,
) -> Value<'static> {
    let (_, rows) = crate::system_catalog::synth_pg_description(cat);
    rows.iter()
        .find(|r| {
            matches!(
                (&r.values[0], &r.values[1], &r.values[2]),
                (Value::Int(o), Value::Int(c), Value::Int(s))
                    if i64::from(*o) == oid && i64::from(*c) == classoid && *s == subid
            )
        })
        .map_or(Value::Null, |r| r.values[3].clone())
}

#[cfg(test)]
mod arity_table_generator {
    /// v7.39.2 — the candidate names, taken from the dispatch's own match
    /// arms.
    ///
    /// Reading the source is mechanical and both failure modes are safe:
    /// a name missed is a name the table does not judge, and a string
    /// picked up that is not a function answers "unknown function" to
    /// every count, so no count is marked refused. Under-refusing is the
    /// only direction this can be wrong in.
    pub(super) fn dispatch_names() -> alloc::vec::Vec<alloc::string::String> {
        let mut out: alloc::vec::Vec<alloc::string::String> = alloc::vec::Vec::new();
        // v7.39.3 — every source the dispatch spans, and every arm
        // SHAPE.
        //
        // This read three files and only arms that ENDED in `=>` or
        // `=> {`, so a one-line arm — `"host" => inet::inet_host(args),`,
        // which is most of them — was invisible. The consequence was not
        // a missing row but a WRONG SENTENCE: names outside the table are
        // never refused before the scan, so `SELECT host('a','b')` fell
        // through to row time, where a literal has become `text` and the
        // signature read `host(text, text)` where PostgreSQL 18.6 says
        // `host(unknown, unknown)`.
        //
        // Both failure modes stay safe: a name missed is a name the table
        // does not judge, and a string picked up that is not a function
        // answers "unknown function" to every count, so no count is
        // marked refused. Under-refusing remains the only direction this
        // can be wrong in.
        for src in [
            include_str!("functions.rs"),
            include_str!("datetime.rs"),
            include_str!("regexp.rs"),
            include_str!("strings.rs"),
            include_str!("encoding.rs"),
            include_str!("inet.rs"),
            include_str!("textsearch.rs"),
            include_str!("format.rs"),
            include_str!("math.rs"),
            include_str!("values.rs"),
            include_str!("cast.rs"),
            include_str!("binop.rs"),
            // 9.0.0 — the layers ABOVE the scalar dispatch. A name
            // answered there (`coercibility`) is a function a query can
            // call, and the known-name table is a whitelist.
            include_str!("../eval.rs"),
        ] {
            for line in src.lines() {
                let t = line.trim();
                // Everything left of the arm's `=>`; a line without one
                // is not an arm — EXCEPT a continuation line of a
                // multi-line arm, which starts with `|`.
                //
                // 9.0.0 — that exception was missing, so a name on a
                // continuation line was invisible: `strict_word_similarity_op`
                // was absent from the table while its three siblings in the
                // SAME arm were present, because each of those happens to
                // appear on an `=>` line somewhere else in the file.
                // Under-refusal is the module's safe direction, but the tool
                // was covering less than it looked like it did.
                // 9.0.0 — the WHOLE line, not the part left of `=>`.
                // A multi-line arm's FIRST alternative sits on a line
                // with neither `=>` nor a leading `|`
                // (`"xml_is_well_formed"` above
                // `| "xml_is_well_formed_document" =>`), so it was
                // invisible while its siblings were found. That is
                // harmless for the arity table — a name it does not
                // judge — and NOT harmless for the known-name table,
                // which `validate_function_names` uses as a whitelist:
                // 107 tests refused a real function.
                //
                // Widening to every line cannot over-collect either:
                // the filter takes only identifier-shaped lowercase
                // strings, and a string that is not a function answers
                // "does not exist" to every probe, so it enters neither
                // table.
                let _ = t.split_once("=>");
                let mut rest = t;
                while let Some(i) = rest.find('"') {
                    rest = &rest[i + 1..];
                    let Some(j) = rest.find('"') else { break };
                    let name = &rest[..j];
                    rest = &rest[j + 1..];
                    if !name.is_empty()
                        && name
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                    {
                        out.push(alloc::string::String::from(name));
                    }
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// v7.39.2 — the checked-in table still describes this dispatch.
    ///
    /// A generated table that nothing re-derives is a table that drifts.
    /// This re-derives it and fails on any difference, so changing a
    /// function's accepted counts without regenerating `eval/arity.rs`
    /// is a red test rather than a query silently refused — or silently
    /// allowed — before the scan.
    #[test]
    fn arity_table_is_current() {
        let mut derived: alloc::vec::Vec<(alloc::string::String, alloc::vec::Vec<usize>)> =
            alloc::vec::Vec::new();
        for name in dispatch_names() {
            let refused: alloc::vec::Vec<usize> = (0..=8)
                .filter(|n| super::probe_refuses_arity(&name, *n))
                .collect();
            if !refused.is_empty() {
                derived.push((name, refused));
            }
        }
        let checked = crate::eval::arity::REFUSED_ARITIES;
        assert_eq!(
            derived.len(),
            checked.len(),
            "eval/arity.rs has {} rows, this dispatch derives {} — regenerate it",
            checked.len(),
            derived.len()
        );
        for ((dn, dr), (cn, cr)) in derived.iter().zip(checked.iter()) {
            assert_eq!(dn.as_str(), *cn, "row order or membership changed");
            assert_eq!(dr.as_slice(), *cr, "{dn}: accepted counts changed");
        }
    }

    /// 9.0.0 — the names the dispatch KNOWS, re-derived.
    ///
    /// `validate_function_names` refuses a call before the scan, so this
    /// table being wrong in the OVER direction refuses a real function.
    /// It is checked in and re-derived here for that reason.
    #[test]
    fn known_names_table_is_current() {
        let derived: alloc::vec::Vec<alloc::string::String> = dispatch_names()
            .into_iter()
            .filter(|n| super::probe_knows_name(n))
            .collect();
        let checked = crate::eval::arity::KNOWN_FUNCTION_NAMES;
        assert_eq!(
            derived.len(),
            checked.len(),
            "eval/arity.rs knows {} names, this dispatch derives {} — regenerate it",
            checked.len(),
            derived.len()
        );
        for (d, c) in derived.iter().zip(checked.iter()) {
            assert_eq!(d.as_str(), *c, "membership or order changed");
        }
    }

    /// Print the known-name table, so it can be checked in.
    #[test]
    #[ignore]
    fn print_known_names_table() {
        let rows: alloc::vec::Vec<alloc::string::String> = dispatch_names()
            .into_iter()
            .filter(|n| super::probe_knows_name(n))
            .map(|n| alloc::format!("    \"{n}\","))
            .collect();
        panic!(
            "KNOWN_NAMES_BEGIN\n{}\nKNOWN_NAMES_END rows={}",
            rows.join("\n"),
            rows.len()
        );
    }

    /// Print the table this build derives, so it can be checked in.
    /// Ignored by default — it is a generator, not an assertion.
    #[test]
    #[ignore]
    fn print_arity_table() {
        let mut rows: alloc::vec::Vec<alloc::string::String> = alloc::vec::Vec::new();
        for name in dispatch_names() {
            let refused: alloc::vec::Vec<usize> = (0..=8)
                .filter(|n| super::probe_refuses_arity(&name, *n))
                .collect();
            if refused.is_empty() {
                continue;
            }
            rows.push(alloc::format!("    (\"{name}\", &{refused:?}),"));
        }
        // The crate is `no_std`, so the table comes out through the
        // one channel a test always has: the panic message.
        panic!(
            "ARITY_TABLE_BEGIN\n{}\nARITY_TABLE_END rows={}",
            rows.join("\n"),
            rows.len()
        );
    }
}
