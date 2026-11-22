//! What PostgreSQL 18.6's analysis refuses in a join's `USING` list: a
//! name written twice (42701), one the left side has not or has more than
//! once, one the right side has not (42703, 42702). A column an earlier
//! `USING` merged counts once on the left.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::SelectStatement;
use spg_storage::Catalog;

use crate::EngineError;

fn raised(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Eval(crate::eval::EvalError::Raised {
        sqlstate: sqlstate.into(),
        message,
    })
}

/// Refuse a `USING` list of `s`'s joins the relations it joins cannot
/// answer; nothing where the relations' columns are not all known.
pub(crate) fn refuse_bad_using(cat: &Catalog, s: &SelectStatement) -> Result<(), EngineError> {
    let Some(from) = &s.from else {
        return Ok(());
    };
    if from.joins.iter().all(|j| j.using_cols.is_none()) {
        return Ok(());
    }
    let Some(scope) = crate::row_stars::from_scope(cat, s, &crate::row_stars::ctes_of(s)) else {
        return Ok(());
    };
    let count =
        |cols: &[String], name: &str| cols.iter().filter(|c| c.eq_ignore_ascii_case(name)).count();
    let mut left: Vec<String> = scope[0].1.clone();
    for (j, (_, right)) in from.joins.iter().zip(&scope[1..]) {
        // a comma starts a new item, which a later join's left side is alone
        if j.comma {
            left = right.clone();
            continue;
        }
        let Some(using) = &j.using_cols else {
            left.extend(right.iter().cloned());
            continue;
        };
        for (i, c) in using.iter().enumerate() {
            if using[..i].iter().any(|d| d.eq_ignore_ascii_case(c)) {
                return Err(raised(
                    "42701",
                    format!("column name \"{c}\" appears more than once in USING clause"),
                ));
            }
        }
        for (side, cols) in [("left", &left), ("right", right)] {
            for c in using {
                match count(cols, c) {
                    0 => {
                        return Err(raised(
                            "42703",
                            format!(
                                "column \"{c}\" specified in USING clause does not exist in {side} table"
                            ),
                        ));
                    }
                    1 => {}
                    _ => {
                        return Err(raised(
                            "42702",
                            format!(
                                "common column name \"{c}\" appears more than once in {side} table"
                            ),
                        ));
                    }
                }
            }
        }
        // the merged columns come once, from the left
        left.extend(right.iter().filter(|c| count(using, c) == 0).cloned());
    }
    Ok(())
}
