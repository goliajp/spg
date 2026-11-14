//! The SQL/XML calls, as PostgreSQL 18.6 answers them: XMLPARSE,
//! XMLELEMENT with its attributes, XMLFOREST, XMLSERIALIZE (INDENT lays a
//! document's elements out two spaces a level), XMLPI, XMLROOT and
//! `x IS DOCUMENT`. SPG carries an xml value as its text.

use alloc::borrow::Cow;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{DataType, Row, Value};

use super::{EvalContext, EvalError};

mod tree;
use tree::{indented, is_document};

fn xml(s: String) -> Value<'static> {
    Value::Xml(Cow::Owned(s))
}

fn mismatch(detail: String) -> EvalError {
    EvalError::TypeMismatch { detail }
}

/// `v`, of the static type `ty` where it is known, as PostgreSQL maps a
/// value into XML: an xml value as it is, a boolean `true`, a timestamp in
/// ISO form with its `T` (and a timestamptz its `+00:00`), a bytea in base64,
/// an array an `<element>` each, anything else its text escaped; `quote`
/// escapes a double quote too, for an attribute.
fn escaped(v: &Value<'_>, ty: Option<DataType>, quote: bool) -> String {
    let iso = |t: String| t.replacen(' ', "T", 1);
    let raw = match (v, ty) {
        (Value::Xml(s), _) if !quote => return s.to_string(),
        (Value::Bool(b), _) => String::from(if *b { "true" } else { "false" }),
        (Value::Timestamp(_), Some(DataType::Timestamptz)) => {
            let mut t = iso(super::values::value_to_text_typed(
                v,
                &DataType::Timestamptz,
            ));
            let b = t.as_bytes();
            let n = b.len();
            if n >= 3
                && matches!(b[n - 3], b'+' | b'-')
                && b[n - 2..].iter().all(u8::is_ascii_digit)
            {
                t.push_str(":00");
            }
            t
        }
        (Value::Timestamp(_), _) => iso(super::strings::value_to_format_text(v)),
        (Value::Bytes(_), _) => {
            match super::encoding::encode_text(&[v.clone().into_owned(), Value::text("base64")]) {
                Ok(Value::Text(t)) => t.replace('\n', ""),
                _ => super::strings::value_to_format_text(v),
            }
        }
        _ if let Some(items) = super::values::array_elements(v) => {
            let inner = ty.and_then(crate::conversions::array_element_type);
            let mut out = String::new();
            for e in items.iter().filter(|e| !e.is_null()) {
                out.push_str("<element>");
                out.push_str(&escaped(e, inner, false));
                out.push_str("</element>");
            }
            return out;
        }
        (other, _) => super::strings::value_to_format_text(other),
    };
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if quote => out.push_str("&quot;"),
            o => out.push(o),
        }
    }
    out
}

fn text_of(v: &Value<'_>) -> String {
    match v {
        Value::Text(s) | Value::Xml(s) => s.to_string(),
        other => super::strings::value_to_format_text(other),
    }
}

/// `XMLPARSE(DOCUMENT|CONTENT src …)`: a document holds one root element.
pub(super) fn parse(args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    let (src, mode) = match args {
        [Value::Null, ..] => return Ok(Value::Null),
        [src, Value::Text(m), ..] => (text_of(src), m.as_ref()),
        _ => return Err(mismatch("__xmlparse(): text source expected".into())),
    };
    if mode == "document" && !is_document(&src) {
        return Err(mismatch(alloc::format!("invalid XML document: {src:?}")));
    }
    Ok(xml(src))
}

/// `XMLELEMENT(NAME n, XMLATTRIBUTES(…), content …)`, lowered to the name,
/// the attribute count, the attributes' name/value pairs and the content.
pub(super) fn element(args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    let typed: Vec<_> = args
        .iter()
        .map(|v| (v.clone().into_owned(), None))
        .collect();
    element_typed(&typed)
}

type Typed = (Value<'static>, Option<DataType>);

fn element_typed(args: &[Typed]) -> Result<Value<'static>, EvalError> {
    let [(name, _), (count, _), rest @ ..] = args else {
        return Err(mismatch("xmlelement() needs an element name".into()));
    };
    let count = match count {
        Value::Int(n) => usize::try_from(*n).unwrap_or(0),
        Value::BigInt(n) => usize::try_from(*n).unwrap_or(0),
        _ => 0,
    };
    let (attrs, content) = rest.split_at((count * 2).min(rest.len()));
    let name = text_of(name);
    let mut out = alloc::format!("<{name}");
    for pair in attrs.chunks(2) {
        if let [(n, _), (v, ty)] = pair
            && !v.is_null()
        {
            out.push_str(&alloc::format!(
                " {}=\"{}\"",
                text_of(n),
                escaped(v, *ty, true)
            ));
        }
    }
    let body: String = content
        .iter()
        .filter(|(v, _)| !v.is_null())
        .map(|(v, ty)| escaped(v, *ty, false))
        .collect();
    if body.is_empty() {
        out.push_str("/>");
    } else {
        out.push_str(&alloc::format!(">{body}</{name}>"));
    }
    Ok(xml(out))
}

/// `XMLFOREST(v AS n, …)`, lowered to name/value pairs; a NULL value
/// leaves its element out.
pub(super) fn forest(args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    let typed: Vec<_> = args
        .iter()
        .map(|v| (v.clone().into_owned(), None))
        .collect();
    forest_typed(&typed)
}

fn forest_typed(args: &[Typed]) -> Result<Value<'static>, EvalError> {
    if args.len() % 2 != 0 {
        return Err(mismatch("xmlforest() expects name/value pairs".into()));
    }
    let mut out = String::new();
    for pair in args.chunks(2) {
        if let [(n, _), (v, ty)] = pair
            && !v.is_null()
        {
            let n = text_of(n);
            out.push_str(&alloc::format!("<{n}>{}</{n}>", escaped(v, *ty, false)));
        }
    }
    Ok(xml(out))
}

/// Whether `name` is one of the calls the SQL/XML syntax lowers onto.
pub(crate) fn is_syntax_call(name: &str) -> bool {
    matches!(
        name,
        "__xmlserialize" | "__xmlpi" | "__xmlroot" | "__xml_is_document"
    )
}

/// The four calls answered from their syntax: `None` for any other name.
pub(super) fn answer(
    name: &str,
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let call = match name {
        "xmlelement" | "xmlforest" => return Some(mapped(name, args, row, ctx)),
        "__xmlserialize" => serialize,
        "__xmlpi" => pi,
        "__xmlroot" => root,
        "__xml_is_document" => is_document_call,
        _ => return super::xpath::answer_call(name, args, row, ctx),
    };
    Some(call(args, row, ctx))
}

/// XMLELEMENT and XMLFOREST over each value's static type, which a
/// timestamptz needs to be told from a timestamp.
fn mapped(
    name: &str,
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let typed = (args.iter())
        .map(|a| {
            Ok((
                super::eval_expr(a, row, ctx)?,
                crate::describe::describe_expr_type(a, ctx.columns),
            ))
        })
        .collect::<Result<Vec<Typed>, EvalError>>()?;
    if name == "xmlelement" {
        element_typed(&typed)
    } else {
        forest_typed(&typed)
    }
}

type Values = Vec<Value<'static>>;

fn values(args: &[Expr], row: &Row<'static>, ctx: &EvalContext<'_>) -> Result<Values, EvalError> {
    args.iter().map(|a| super::eval_expr(a, row, ctx)).collect()
}

fn word<'a>(v: &'a Value<'_>) -> &'a str {
    match v {
        Value::Text(s) => s,
        _ => "",
    }
}

fn is_document_call(
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    match values(args, row, ctx)?.as_slice() {
        [Value::Null] => Ok(Value::Null),
        [v] => Ok(Value::Bool(is_document(&text_of(v)))),
        _ => Err(mismatch("IS DOCUMENT takes one xml value".into())),
    }
}

fn pi(
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let vals = values(args, row, ctx)?;
    let refused = |detail: &str| {
        mismatch(alloc::format!(
            "invalid XML processing instruction\nDETAIL:  {detail}"
        ))
    };
    let target = vals.first().map(word).unwrap_or_default();
    if target.eq_ignore_ascii_case("xml") {
        return Err(refused(
            "XML processing instruction target name cannot be \"xml\".",
        ));
    }
    match vals.get(1) {
        None => Ok(xml(alloc::format!("<?{target}?>"))),
        Some(Value::Null) => Ok(Value::Null),
        Some(v) => {
            let body = text_of(v);
            if body.contains("?>") {
                return Err(refused("XML processing instruction cannot contain \"?>\"."));
            }
            Ok(xml(alloc::format!("<?{target} {}?>", body.trim_start())))
        }
    }
}

/// `<?xml …?>` at the head of `s`: its version and standalone, and the rest.
fn declaration(s: &str) -> (Option<String>, Option<bool>, &str) {
    let Some(rest) = s.strip_prefix("<?xml") else {
        return (None, None, s);
    };
    let Some(end) = rest.find("?>") else {
        return (None, None, s);
    };
    let decl = &rest[..end];
    let attr = |key: &str| {
        let at = decl.find(key)? + key.len();
        let tail = decl[at..].trim_start().strip_prefix('=')?.trim_start();
        let quote = tail.chars().next()?;
        let body = &tail[1..];
        Some(String::from(&body[..body.find(quote)?]))
    };
    let standalone = attr("standalone").map(|v| v == "yes");
    (attr("version"), standalone, &rest[end + 2..])
}

/// `XMLROOT(x, VERSION v|NO VALUE [, STANDALONE …])`: the declaration is
/// written only where it says more than the defaults (version 1.0, no
/// standalone); an omitted STANDALONE keeps the value's own.
fn root(
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let vals = values(args, row, ctx)?;
    let [src, standalone, version @ ..] = vals.as_slice() else {
        return Err(mismatch("__xmlroot(): malformed".into()));
    };
    if src.is_null() {
        return Ok(Value::Null);
    }
    let whole = text_of(src);
    let (_, own, body) = declaration(&whole);
    let version = match version {
        [Value::Null] | [] => None,
        [v] => Some(text_of(v)),
        _ => None,
    };
    let standalone = match word(standalone) {
        "yes" => Some(true),
        "no" => Some(false),
        "no value" => None,
        _ => own,
    };
    let plain = version.as_deref().is_none_or(|v| v == "1.0") && standalone.is_none();
    if plain {
        return Ok(xml(String::from(body)));
    }
    let mut out = alloc::format!("<?xml version=\"{}\"", version.as_deref().unwrap_or("1.0"));
    if let Some(yes) = standalone {
        out.push_str(if yes {
            " standalone=\"yes\""
        } else {
            " standalone=\"no\""
        });
    }
    out.push_str("?>");
    out.push_str(body);
    Ok(xml(out))
}

/// `XMLSERIALIZE(DOCUMENT|CONTENT x AS type [[NO] INDENT])`, its type
/// carried as a cast of NULL.
fn serialize(
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let [src, mode, Expr::Cast { target, .. }, indent] = args else {
        return Err(mismatch("__xmlserialize(): malformed".into()));
    };
    let src = super::eval_expr(src, row, ctx)?;
    if src.is_null() {
        return Ok(Value::Null);
    }
    let text = text_of(&src);
    let word_of = |e: &Expr| match e {
        Expr::Literal(spg_sql::ast::Literal::String(s)) => s.clone(),
        _ => String::new(),
    };
    if word_of(mode) == "document" && !is_document(&text) {
        return Err(mismatch("not an XML document".into()));
    }
    let laid = if word_of(indent) == "indent" {
        indented(&text)
    } else {
        text
    };
    // the text is assigned to the type, so a varchar(3) refuses a longer
    // one rather than cutting it
    let (shown, limit) = match crate::describe::describe_expr_type(&args[2], ctx.columns) {
        Some(spg_storage::DataType::Varchar(n)) => ("character varying", n),
        Some(spg_storage::DataType::Char(n)) => ("character", n),
        _ => ("", u32::MAX),
    };
    if laid.chars().count() > usize::try_from(limit).unwrap_or(usize::MAX) {
        return Err(mismatch(alloc::format!(
            "value too long for type {shown}({limit})"
        )));
    }
    super::cast::cast_value(Value::text(laid), target.clone())
}
