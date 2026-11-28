//! Where PostgreSQL points an aggregate or a window function refused for
//! the clause it stands in: at the call.

use spg_engine::EngineError;
use spg_engine::aggregate::is_aggregate_name;
use spg_sql::element_position::{
    call_position_after, call_position_from, call_position_preferring_group_by,
    enclosing_call_position,
};
use spg_sql::lexer::Token;

use super::PG;

const WINDOW: [&str; 11] = [
    "row_number",
    "rank",
    "dense_rank",
    "percent_rank",
    "cume_dist",
    "ntile",
    "lag",
    "lead",
    "first_value",
    "last_value",
    "nth_value",
];

/// Where the call `misplaced_call` found refused stands.
pub(super) enum Site {
    GroupBy,
    // a subquery computes it for this query: around a column it reads
    Around(usize),
    // an argument of a function in FROM: the first call from where it starts
    From(usize),
    // the first call after the clause begins
    After { clause: &'static str, sets: bool },
}

/// `None` when `e` refuses no aggregate or window function for its clause.
pub(super) fn misplaced_call(e: &EngineError) -> Option<Site> {
    let (_, msg) = super::engine_error_to_wire(e);
    let bare = crate::strip_internal_error_prefixes(&msg);
    if bare == "aggregate functions are not allowed in GROUP BY" {
        return Some(Site::GroupBy);
    }
    // a SQL/JSON DEFAULT behavior's call the engine refused (the parser's
    // refusals carry their own token)
    let engine = !matches!(e, EngineError::Parse(_));
    let default_refusal = match bare {
        "can only specify a constant, non-aggregate function, or operator expression for DEFAULT" => {
            Some(false)
        }
        "DEFAULT expression must not return a set" => Some(true),
        _ => None,
    };
    if engine && let Some(sets) = default_refusal {
        return Some(Site::After {
            clause: "DEFAULT",
            sets,
        });
    }
    if bare.starts_with("aggregate functions are not allowed in ")
        && let Some(t) = e.error_token()
    {
        return Some(if bare.ends_with("functions in FROM") {
            Site::From(t)
        } else {
            Site::Around(t)
        });
    }
    if bare == "aggregate functions are not allowed in functions in FROM" {
        return Some(Site::After {
            clause: "FROM",
            sets: false,
        });
    }
    let clause = bare
        .strip_prefix("aggregate functions are not allowed in ")
        .or_else(|| bare.strip_prefix("window functions are not allowed in "))
        .or_else(|| bare.strip_prefix("set-returning functions are not allowed in "))?;
    let known = [
        "WHERE",
        "HAVING",
        "RETURNING",
        "UPDATE",
        "VALUES",
        "JOIN conditions",
        "MERGE WHEN conditions",
    ];
    let clause = known.into_iter().find(|k| *k == clause)?;
    Some(Site::After {
        clause,
        sets: bare.starts_with("set-returning"),
    })
}

impl Site {
    pub(super) fn position(self, sql: &str) -> Option<usize> {
        match self {
            Site::GroupBy => call_position_preferring_group_by(sql, PG, is_aggregate_name),
            Site::Around(t) => enclosing_call_position(sql, PG, t, is_aggregate_name),
            Site::From(t) => call_position_from(sql, PG, t, is_aggregate_name),
            Site::After { clause, sets } => call_position_after(
                sql,
                PG,
                |t| begins(clause, t),
                |n| {
                    if sets {
                        spg_engine::is_set_call(n)
                    } else {
                        is_aggregate_name(n) || WINDOW.iter().any(|w| n.eq_ignore_ascii_case(w))
                    }
                },
            ),
        }
    }
}

fn begins(clause: &str, t: &Token) -> bool {
    let word = |w: &str| matches!(t, Token::Ident(n) if n.eq_ignore_ascii_case(w));
    match clause {
        "WHERE" => matches!(t, Token::Where),
        "HAVING" => matches!(t, Token::Having),
        "UPDATE" => word("set"),
        "VALUES" => matches!(t, Token::Values) || word("values"),
        "JOIN conditions" => matches!(t, Token::On),
        "MERGE WHEN conditions" => word("when"),
        "DEFAULT" => matches!(t, Token::Default) || word("default"),
        "FROM" => matches!(t, Token::From),
        _ => word("returning"),
    }
}
