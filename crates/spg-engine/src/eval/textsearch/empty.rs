//! The empty tsquery: what PostgreSQL makes of text it finds nothing to
//! search for in, and the notice that says so.

use alloc::format;
use alloc::string::String;

use spg_storage::{TsQueryAst, Value};

use crate::eval::EvalContext;

/// The query PostgreSQL makes of text it finds nothing to search for in.
pub(super) fn empty_query() -> TsQueryAst {
    TsQueryAst::Term {
        word: String::new(),
        weight_mask: 0,
    }
}

pub(crate) fn tsquery_is_empty(q: &TsQueryAst) -> bool {
    matches!(q, TsQueryAst::Term { word, .. } if word.is_empty())
}

/// `q`, with the notice PostgreSQL gives when it is empty: the text held no
/// operand at all (`written` is what the message quotes), or only stopwords.
pub(super) fn noticed(
    q: TsQueryAst,
    operands: bool,
    written: &str,
    ctx: &EvalContext<'_>,
) -> Value<'static> {
    if tsquery_is_empty(&q)
        && let Some(e) = ctx.engine
    {
        let message = if operands {
            String::from(
                "text-search query contains only stop words or doesn't contain lexemes, ignored",
            )
        } else {
            format!("text-search query doesn't contain lexemes: \"{written}\"")
        };
        e.eval_notices
            .lock()
            .push((crate::NoticeSeverity::Notice, message));
    }
    Value::TsQuery(q)
}

/// `'…'::tsquery`, with the notice an empty one gives.
pub(crate) fn cast(
    text: &str,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, crate::eval::EvalError> {
    match crate::eval::cast::cast_value(Value::text(text), spg_sql::ast::CastTarget::TsQuery)? {
        Value::TsQuery(q) => Ok(noticed(q, false, text, ctx)),
        other => Ok(other),
    }
}

/// Whether `text` holds a word the parser would hand a dictionary.
pub(super) fn has_words(text: &str) -> bool {
    !crate::fts::tokenize(text).is_empty()
}

/// `q` with its empty parts taken out, as PostgreSQL combines queries: an
/// empty side of `&`, `|` or `<->` leaves the other, and `!` of an empty
/// query is empty.
pub(crate) fn drop_empty(q: TsQueryAst) -> TsQueryAst {
    use alloc::boxed::Box;
    let pair = |a: Box<TsQueryAst>,
                b: Box<TsQueryAst>,
                join: &dyn Fn(Box<TsQueryAst>, Box<TsQueryAst>) -> TsQueryAst| {
        let (a, b) = (drop_empty(*a), drop_empty(*b));
        if tsquery_is_empty(&a) {
            b
        } else if tsquery_is_empty(&b) {
            a
        } else {
            join(Box::new(a), Box::new(b))
        }
    };
    match q {
        TsQueryAst::And(a, b) => pair(a, b, &TsQueryAst::And),
        TsQueryAst::Or(a, b) => pair(a, b, &TsQueryAst::Or),
        TsQueryAst::Phrase {
            left,
            right,
            distance,
        } => pair(left, right, &|left, right| TsQueryAst::Phrase {
            left,
            right,
            distance,
        }),
        TsQueryAst::Not(x) => {
            let x = drop_empty(*x);
            if tsquery_is_empty(&x) {
                x
            } else {
                TsQueryAst::Not(Box::new(x))
            }
        }
        term => term,
    }
}
