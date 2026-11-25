//! A value cast to a user enum or domain.

use super::*;

/// v7.38 (read01 P6.40) — enforce a user DOMAIN's NOT NULL + CHECK constraints
/// on a value being cast to it (`x::domain`). NULL fails a NOT NULL domain;
/// otherwise every CHECK (which references the pseudo-column `VALUE`) must not
/// evaluate to false. Returns the value unchanged when all constraints pass.
pub(crate) fn apply_domain_constraints<'a>(
    v: Value<'a>,
    dom: &spg_storage::DomainDef,
    name: &str,
    cat: &spg_storage::Catalog,
) -> Result<Value<'a>, EvalError> {
    if matches!(v, Value::Null) {
        // A NOT NULL anywhere in the chain rejects a NULL.
        let mut cur = Some(dom);
        while let Some(d) = cur {
            if !d.nullable {
                return Err(EvalError::TypeMismatch {
                    detail: crate::reg_names::domain_null_error(cat, name),
                });
            }
            cur = d
                .base_domain
                .as_ref()
                .and_then(|p| cat.domain_types().get(p.as_str()));
        }
        return Ok(v);
    }
    // v7.39 (round 259) — walk the domain chain BASE-FIRST (probed: a
    // value violating both a parent's and the child's constraint reports
    // the PARENT's). The message names the domain being cast TO, but the
    // constraint that actually failed — `value for domain pchild violates
    // check constraint "pbase_check"`.
    let mut chain: alloc::vec::Vec<&spg_storage::DomainDef> = alloc::vec![dom];
    let mut cur = dom;
    while let Some(parent) = cur
        .base_domain
        .as_ref()
        .and_then(|p| cat.domain_types().get(p.as_str()))
    {
        // A cycle cannot be created through CREATE DOMAIN (the parent must
        // already exist), but stop defensively rather than loop forever.
        if chain.iter().any(|d| core::ptr::eq(*d, parent)) {
            break;
        }
        chain.push(parent);
        cur = parent;
    }
    // a domain over an enum takes only the enum's labels, checked first
    if let Some(en) = cat
        .domain_enum_base(name)
        .and_then(|e| cat.enum_types().get(e).map(|d| (e, d)))
    {
        apply_enum_cast(v.clone(), en.1, en.0)?;
    }
    // a domain over a row type holds that type's rows, its stored form too
    let v = match cat
        .domain_composite_base(name)
        .and_then(|c| cat.composite_types().get(c).map(|d| (c, d)))
    {
        Some((c, comp)) => {
            let ctx = EvalContext::new(&[], None).with_catalog(cat);
            let v = resolve::json_to_composite(&v, c, &ctx).unwrap_or_else(|| v.into_owned());
            apply_composite_cast_in(v, comp, Some(cat))?
        }
        None => v,
    };
    chain.reverse();
    for owner in chain {
        apply_domain_checks_of(&v, owner, name, cat)?;
    }
    Ok(v)
}

/// v7.39 (round 259) — run ONE domain's own CHECK list against `v`. The
/// error names `target` (the domain the value is being cast to) and
/// `owner` (whose constraint failed); for a single-level domain they are
/// the same, which is the pre-259 wording.
fn apply_domain_checks_of(
    v: &Value<'_>,
    dom: &spg_storage::DomainDef,
    target: &str,
    cat: &spg_storage::Catalog,
) -> Result<(), EvalError> {
    let name = target;
    for chk in &dom.checks {
        let src = &chk.expr;
        // v7.39 (round 260) — report the constraint that failed by NAME.
        let owner = chk.name.as_str();
        let expr = spg_sql::parser::parse_expression(src).map_err(|e| EvalError::TypeMismatch {
            detail: alloc::format!("domain {name} CHECK ({src:?}) failed to re-parse: {e:?}"),
        })?;
        let synth_cols = alloc::vec![spg_storage::ColumnSchema::new(
            "value",
            dom.base_type,
            dom.nullable,
        )];
        // the catalog, for the functions the constraint calls
        let synth_ctx = EvalContext::new(&synth_cols, None).with_catalog(cat);
        // Owned copy so the temporary row doesn't borrow `v`'s lifetime.
        let synth_row = spg_storage::Row {
            values: alloc::vec![v.clone().into_owned()],
        };
        let r = eval_expr(&expr, &synth_row, &synth_ctx)?;
        if matches!(r, Value::Bool(false)) {
            return Err(EvalError::TypeMismatch {
                detail: crate::reg_names::domain_check_error(cat, name, owner),
            });
        }
    }
    Ok(())
}

use crate::ddl::domain_type::as_column;

/// An explicit cast to a domain, its base type first.
pub(super) fn cast_to_domain(
    v: Value<'static>,
    dom: &spg_storage::DomainDef,
    name: &str,
    cat: &spg_storage::Catalog,
) -> Result<Value<'static>, EvalError> {
    let user_base =
        cat.domain_enum_base(name).is_some() || cat.domain_composite_base(name).is_some();
    let v = if user_base {
        v
    } else {
        // then sized as the domain's type says: an explicit cast cuts each element
        let v = to_base_type(v, dom.base_type)?;
        let v = crate::conversions::truncate_to_column_fsp(v, &as_column(dom));
        let pad = dom.base_type == spg_storage::DataType::CharArray;
        match dom.elem_len {
            Some(n) => crate::char_arrays::cast(v, n, pad),
            None => v,
        }
    };
    apply_domain_constraints(v, dom, name, cat)
}

/// A value cast to a domain is first cast to its base type: `'15'::pos`
/// compares as the integer 15, and a length or precision truncates or
/// rounds as a cast to `varchar(3)` does.
fn to_base_type(
    v: Value<'static>,
    base: spg_storage::DataType,
) -> Result<Value<'static>, EvalError> {
    use spg_storage::DataType as D;
    if v.is_null() {
        return Ok(v);
    }
    let name = match base {
        D::Varchar(n) if n > 0 => alloc::format!("varchar({n})"),
        D::Char(n) if n > 0 => alloc::format!("char({n})"),
        D::Numeric { precision, scale } if precision > 0 => {
            alloc::format!("numeric({precision},{scale})")
        }
        _ => {
            return crate::conversions::coerce_value(v, base, "", 0).map_err(|e| match e {
                crate::EngineError::Eval(e) => e,
                e => EvalError::TypeMismatch {
                    detail: alloc::format!("{e}"),
                },
            });
        }
    };
    super::cast::cast_value_ref_in(v, &spg_sql::ast::CastTarget::Named(name), false)
}

pub(crate) fn apply_enum_cast<'a>(
    v: Value<'a>,
    en: &spg_storage::EnumDef,
    name: &str,
) -> Result<Value<'a>, EvalError> {
    match &v {
        Value::Null => Ok(v),
        Value::Text(s) => {
            if en.labels.iter().any(|l| l.as_str() == s.as_ref()) {
                Ok(v)
            } else {
                Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "invalid input value for enum {}: {s:?}",
                        spg_sql::namespace::display_key(name)
                    ),
                })
            }
        }
        other => Err(EvalError::TypeMismatch {
            detail: alloc::format!(
                "cannot cast {} to enum {name}",
                crate::conversions::pg_type_name_for_error_opt(other.data_type())
            ),
        }),
    }
}
