//! `xpath`, `xpath_exists` and `XMLEXISTS`, as PostgreSQL 18.6 answers
//! them through libxml: the document parsed, the XPath 1.0 expression
//! evaluated over it, and each resulting node written out as xml.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr};
use spg_storage::{Row, Value};

use super::{EvalContext, EvalError};

mod ast;
mod axes;
mod dom;
mod dtd;
mod funcs;
mod number;
mod parse;
mod run;
mod serialize;
mod syntax;
pub(crate) mod table;
mod tags;

use axes::NRef;
use dom::Kind;
use run::{Ev, Focus, Val};

fn raised(sqlstate: &'static str, message: String) -> EvalError {
    EvalError::Raised {
        sqlstate: Cow::Borrowed(sqlstate),
        message,
    }
}

/// `xpath(path, doc [, nsmap])`, `xpath_exists(…)` or `xmlexists(path,
/// doc)` over evaluated arguments.
pub(super) fn answer(func: &str, args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    evaluate(func, args)
}

/// Whether PostgreSQL's planner would fold `e` to a constant: a literal or
/// parameter, or one cast of it, but not into xml from another cast.
fn constant(e: &Expr) -> bool {
    match e {
        Expr::Literal(_) | Expr::Placeholder(_) => true,
        Expr::Cast { expr, target } => {
            let into_xml = matches!(target, CastTarget::Named(t) if t == "xml");
            constant(expr) && !(into_xml && matches!(**expr, Expr::Cast { .. }))
        }
        _ => false,
    }
}

/// The two-argument `xpath` and `xpath_exists`, which PostgreSQL defines
/// as SQL functions: when both arguments are constants the planner runs
/// the function body, so an error carries that CONTEXT line; otherwise the
/// body is inlined and it does not.
pub(super) fn answer_call(
    name: &str,
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    if !matches!(name, "xpath" | "xpath_exists") || args.len() != 2 {
        return None;
    }
    let vals = match args
        .iter()
        .map(|a| super::eval_expr(a, row, ctx))
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(v) => v,
        Err(e) => return Some(Err(e)),
    };
    Some(match evaluate(name, &vals) {
        Err(e @ EvalError::Raised { .. }) if args.iter().all(constant) => {
            Err(EvalError::InContext {
                inner: alloc::boxed::Box::new(e),
                context: alloc::format!("SQL function \"{name}\" statement 1"),
            })
        }
        other => other,
    })
}

fn text_arg(v: &Value<'_>) -> String {
    match v {
        Value::Text(s) | Value::Xml(s) => String::from(s.as_ref()),
        other => super::strings::value_to_format_text(other),
    }
}

fn evaluate(func: &str, args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    if args.iter().any(Value::is_null) {
        return Ok(Value::Null);
    }
    let (path, src, map) = match args {
        [p, s] => (p, s, Vec::new()),
        [p, s, m] if func != "xmlexists" => (p, s, mappings(m)?),
        _ => {
            return Err(EvalError::WrongArity {
                name: String::from(func),
                types: String::new(),
            });
        }
    };
    let path = text_arg(path);
    if path.is_empty() {
        return Err(raised("10608", String::from("empty XPath expression")));
    }
    let doc = parse::parse(&text_arg(src)).map_err(|detail| {
        raised(
            "2200M",
            alloc::format!("could not parse XML document\nDETAIL:  {detail}"),
        )
    })?;
    let expr = syntax::compile(&path).map_err(|detail| {
        raised(
            "10608",
            alloc::format!("invalid XPath expression\nDETAIL:  {detail}"),
        )
    })?;
    let ev = Ev {
        doc: &doc,
        map: &map,
    };
    let top = Focus {
        node: NRef::node(0),
        pos: 1,
        size: 1,
    };
    let result = ev.eval(&expr, top).map_err(|detail| {
        raised(
            "10608",
            alloc::format!("could not create XPath object\nDETAIL:  {detail}"),
        )
    })?;
    if func != "xpath" {
        return Ok(Value::Bool(!matches!(&result, Val::Set(s) if s.is_empty())));
    }
    let items = match result {
        Val::Set(nodes) => nodes.into_iter().map(|n| Some(node_xml(&ev, n))).collect(),
        Val::Bool(b) => alloc::vec![Some(String::from(if b { "true" } else { "false" }))],
        Val::Num(x) => alloc::vec![Some(super::format_float(x))],
        Val::Str(s) => alloc::vec![Some(escape(&s))],
    };
    Ok(Value::XmlArray(items))
}

/// The namespace mappings, `ARRAY[ARRAY[prefix, uri], …]`.
fn mappings(v: &Value<'_>) -> Result<Vec<(String, String)>, EvalError> {
    let rows = match v {
        Value::TextArray(items) if items.is_empty() => return Ok(Vec::new()),
        Value::TextArray2D(rows) if rows.iter().all(|r| r.len() == 2) => rows,
        _ => {
            return Err(raised(
                "22000",
                String::from(
                    "invalid array for XML namespace mapping\nDETAIL:  The array must be two-dimensional with length of the second axis equal to 2.",
                ),
            ));
        }
    };
    let mut out = Vec::new();
    for row in rows {
        let (Some(prefix), Some(uri)) = (&row[0], &row[1]) else {
            return Err(raised(
                "22004",
                String::from("neither namespace name nor URI may be null"),
            ));
        };
        if prefix.is_empty() {
            return Err(raised(
                "XX000",
                alloc::format!(
                    "could not register XML namespace with name \"{prefix}\" and URI \"{uri}\""
                ),
            ));
        }
        out.push((prefix.clone(), uri.clone()));
    }
    Ok(out)
}

/// A result node as PostgreSQL shows it: markup written out, an attribute,
/// text or namespace node as its escaped string-value.
fn node_xml(ev: &Ev<'_>, n: NRef) -> String {
    if n.ns == 0 && !matches!(ev.doc.kind(n.id), Kind::Attribute(..) | Kind::Text(_)) {
        return serialize::dump(ev.doc, n.id);
    }
    escape(&ev.string_of(n))
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#x0d;"),
            _ => out.push(c),
        }
    }
    out
}

/// The refusal of `src` read as XML content (`'…'::xml`, `XMLPARSE(CONTENT …)`).
pub(crate) fn content_refusal(src: &str) -> Option<EvalError> {
    let detail = parse::content_error(src)?;
    Some(raised(
        "2200N",
        alloc::format!("invalid XML content\nDETAIL:  {detail}"),
    ))
}

/// The message `src` is refused with as XML content, if it is refused.
pub fn content_message(src: &str) -> Option<String> {
    match content_refusal(src)? {
        EvalError::Raised { message, .. } => Some(message),
        other => Some(alloc::format!("{other}")),
    }
}

/// The refusal of `src` read as an XML document (`XMLPARSE(DOCUMENT …)`).
pub(crate) fn document_refusal(src: &str) -> Option<EvalError> {
    let detail = parse::parse(src).err()?;
    Some(raised(
        "2200M",
        alloc::format!("invalid XML document\nDETAIL:  {detail}"),
    ))
}

/// An xml value as PostgreSQL outputs it: an XML declaration is kept only
/// where it says more than version 1.0 (and never its encoding), and when
/// none is kept, one newline after where it stood is dropped.
pub fn xml_out(s: &str) -> Cow<'_, str> {
    let (version, standalone, rest) = match declaration(s) {
        Some(d) => d,
        None => (None, None, s),
    };
    if version.is_none_or(|v| v == "1.0") && standalone.is_none() {
        return match rest.strip_prefix('\n') {
            Some(r) => Cow::Borrowed(r),
            None if rest.len() == s.len() => Cow::Borrowed(s),
            None => Cow::Borrowed(rest),
        };
    }
    let mut out = alloc::format!("<?xml version=\"{}\"", version.unwrap_or("1.0"));
    if let Some(sa) = standalone {
        out.push_str(&alloc::format!(" standalone=\"{sa}\""));
    }
    out.push_str("?>");
    out.push_str(rest);
    Cow::Owned(out)
}

/// An xml[] as PostgreSQL outputs it, each element through [`xml_out`].
pub(crate) fn xml_array_out(items: &[Option<String>]) -> String {
    let shown: Vec<Option<String>> = (items.iter())
        .map(|i| i.as_deref().map(|s| String::from(xml_out(s))))
        .collect();
    super::format_text_array(&shown)
}

/// `<?xml …?>` at the very start: its version, standalone and what follows.
fn declaration(s: &str) -> Option<(Option<&str>, Option<&str>, &str)> {
    let body = s.strip_prefix("<?xml")?;
    if !body.starts_with([' ', '\t', '\n', '\r']) {
        return None;
    }
    let end = body.find("?>")?;
    let decl = &body[..end];
    let attr = |key: &str| {
        let at = decl.find(key)? + key.len();
        let tail = decl[at..].trim_start().strip_prefix('=')?.trim_start();
        let quote = tail.chars().next().filter(|q| matches!(q, '"' | '\''))?;
        let value = &tail[1..];
        Some(&value[..value.find(quote)?])
    };
    Some((attr("version"), attr("standalone"), &body[end + 2..]))
}
