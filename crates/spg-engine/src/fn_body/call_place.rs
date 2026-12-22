//! Where in a body a refused call is: which statement it is in, and how
//! that statement reads the text of a call.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CreateFunctionStatement, Expr, FunctionArgType};
use spg_sql::element_position::Element;

use crate::EngineError;

/// Each argument of `s` as a typed NULL, with its name: what a body's
/// reference to the parameter is read as.
pub(super) fn typed_nulls(
    s: &CreateFunctionStatement,
) -> Result<Vec<(Option<String>, Expr)>, EngineError> {
    s.args
        .iter()
        .map(|a| {
            let ty = match &a.ty {
                FunctionArgType::Typed(t) => alloc::format!("{t}"),
                FunctionArgType::Raw(r) => r.clone(),
            };
            // read as a body would write the cast, so `s2.color` keeps
            // its schema
            let null = spg_sql::parser::parse_expression(&alloc::format!("NULL::{ty}"))
                .map_err(EngineError::Parse)?;
            Ok((a.name.clone(), null))
        })
        .collect()
}

/// `err`, raised by statement `statement` of the body of `s`: a refused
/// call is looked for in that statement alone, and a string body's, whose
/// text the client's statement holds as one literal, nowhere.
pub(super) fn in_statement(
    err: EngineError,
    s: &CreateFunctionStatement,
    statement: usize,
    scope: &[String],
    doubted: &[String],
    qualified: bool,
) -> EngineError {
    let EngineError::Located {
        at: Element::Call { word, nth },
        inner,
    } = err
    else {
        return err;
    };
    if !s.body_form.is_standard() {
        return EngineError::Unlocated { inner };
    }
    let has = |names: &[String], n: &str| names.iter().any(|c| c.eq_ignore_ascii_case(n));
    let names = s.args.iter().filter_map(|a| a.name.as_deref());
    let hidden = names
        .filter(|n| has(scope, n) || has(doubted, n))
        .chain(has(doubted, "$").then_some("$"))
        .map(String::from)
        .collect();
    EngineError::Located {
        at: Element::BodyCall {
            word,
            nth,
            statement,
            hidden,
            qualified,
        },
        inner,
    }
}

/// Whether `call`, read as a statement of the body of `made` reads it, is
/// the call a refusal worded `said` is about. `hidden` and `qualified` are
/// that statement's, as the refusal carried them.
#[must_use]
pub fn refused_in_body(
    made: &CreateFunctionStatement,
    hidden: &[String],
    qualified: bool,
    call: &Expr,
    said: &str,
) -> bool {
    let Ok(nulls) = typed_nulls(made) else {
        return false;
    };
    let mut read = call.clone();
    if qualified {
        let routine = spg_sql::namespace::relname(&made.name);
        let names: Vec<String> = (made.args.iter())
            .map(|a| a.name.clone().unwrap_or_default())
            .collect();
        crate::routine_qualified::unqualify_in_expr(&mut read, routine, &names);
    }
    let Expr::FunctionCall { name, args, .. } = &mut read else {
        return false;
    };
    let dollars = !hidden.iter().any(|h| h == "$");
    for a in args.iter_mut() {
        if let Some(v) = super::params::as_parameter(a, &nulls, hidden, dollars) {
            *a = v.clone();
        }
    }
    let Some(worded) = crate::operand_types::constant_calls::worded(name, args) else {
        return false;
    };
    said.strip_prefix("type mismatch: ")
        .unwrap_or(said)
        .strip_prefix("function ")
        .and_then(|d| d.strip_prefix(worded.as_str()))
        .is_some_and(|d| d.starts_with(" does not exist") || d.starts_with(" is not unique"))
}

#[cfg(test)]
mod tests {
    use alloc::string::String;

    use spg_sql::ast::{CreateFunctionStatement, Expr, SelectItem, Statement};
    use spg_sql::parser::parse_statement;

    use super::refused_in_body;

    fn call(text: &str) -> Expr {
        let Ok(Statement::Select(s)) = parse_statement(&alloc::format!("SELECT {text}")) else {
            panic!("{text}: not a select");
        };
        let Some(SelectItem::Expr { expr, .. }) = s.items.into_iter().next() else {
            panic!("{text}: no item");
        };
        expr
    }

    fn check(
        made: &CreateFunctionStatement,
        hidden: &[&str],
        qualified: bool,
        said: &str,
        want: &[(&str, bool)],
    ) {
        let hidden: alloc::vec::Vec<String> = hidden.iter().map(|h| String::from(*h)).collect();
        for (text, refused) in want {
            let got = refused_in_body(made, &hidden, qualified, &call(text), said);
            assert_eq!(
                got, *refused,
                "{text}, hidden {hidden:?}, {qualified}, {said}"
            );
        }
    }

    #[test]
    fn a_body_call_is_read_as_its_statement_reads_it() {
        let sql = "CREATE FUNCTION f(n int, m text) RETURNS int LANGUAGE sql RETURN 1";
        let Ok(Statement::CreateFunction(made)) = parse_statement(sql) else {
            panic!("not a function");
        };
        let gone = crate::written_call_refusal(&call("length(7)")).expect("refused");
        let gone = alloc::format!("{gone}");
        check(
            &made,
            &[],
            true,
            &gone,
            &[
                ("length(n)", true),
                ("length($1)", true),
                ("length(f.n)", true),
                ("length(7)", true),
                ("length(n::int)", true),
                ("length(m)", false),
                ("length('x')", false),
                ("length(q)", false),
                ("upper(n)", false),
                ("length(g.n)", false),
                ("length(n + 1)", false),
            ],
        );
        check(
            &made,
            &["n"],
            true,
            &gone,
            &[
                ("length(n)", false),
                ("length($1)", true),
                ("length(f.n)", true),
            ],
        );
        check(&made, &[], false, &gone, &[("length(f.n)", false)]);
        check(
            &made,
            &["$"],
            true,
            &gone,
            &[
                ("length($1)", false),
                ("length(f.n)", false),
                ("length(n)", true),
            ],
        );
        let missing = "function p(integer) does not exist";
        check(
            &made,
            &[],
            true,
            missing,
            &[("p(n)", true), ("p(m)", false)],
        );
        let twice = "function p(integer) is not unique";
        check(&made, &[], true, twice, &[("p(n)", true)]);
        let own = "p(integer) is a procedure";
        check(&made, &[], true, own, &[("p(n)", false)]);
    }
}
