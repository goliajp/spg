//! SQL/JSON path language: the `jsonpath` type's input and output, the
//! `jsonb_path_*` functions (and `_tz` variants), the `@?` / `@@`
//! operators, and the paths of JSON_TABLE.

mod arith;
pub(crate) mod ast;
mod dt;
mod exec;
mod item;
mod lex;
mod method;
mod num;
mod parse;
mod parse_acc;
mod pred;
mod token;

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Value;

use crate::eval::{EvalContext, EvalError};
use crate::json::JsonValue;
use exec::{Cx, Fail, Res};
use item::J;

pub(crate) type JpError = EvalError;

pub(crate) fn err(code: &'static str, msg: impl Into<String>) -> EvalError {
    EvalError::Raised {
        sqlstate: alloc::borrow::Cow::Borrowed(code),
        message: msg.into(),
    }
}

pub(crate) fn syntax_at(msg: &str, near: Option<String>) -> EvalError {
    match near {
        Some(t) => err(
            "42601",
            alloc::format!("{msg} at or near \"{t}\" of jsonpath input"),
        ),
        None => err("42601", alloc::format!("{msg} at end of jsonpath input")),
    }
}

/// `'...'::jsonpath`: validate and return the canonical text
pub(crate) fn canonical(text: &str) -> Result<String, EvalError> {
    Ok(parse::parse(text)?.to_text())
}

fn text_of<'v>(v: &'v Value<'_>) -> Option<&'v str> {
    match v {
        Value::Json(s) | Value::Text(s) => Some(s),
        _ => None,
    }
}

fn doc_of(v: &Value<'_>) -> Result<J, EvalError> {
    let Some(s) = text_of(v) else {
        return Err(EvalError::TypeMismatch {
            detail: alloc::format!(
                "jsonpath target must be jsonb, got {}",
                crate::conversions::pg_type_name_for_error_opt(v.data_type())
            ),
        });
    };
    let parsed = crate::json::parse(s).map_err(|e| EvalError::TypeMismatch {
        detail: alloc::format!("invalid input syntax for type json: {e}"),
    })?;
    Ok(J::from_json(&parsed))
}

/// what one evaluation produced: the items, and whether a swallowed
/// error stopped it
struct Outcome {
    items: Vec<J>,
    res: Result<Res, ()>,
}

struct Call<'c> {
    doc: J,
    path: ast::JsonPath,
    vars: Option<J>,
    nvars: u64,
    silent: bool,
    use_tz: bool,
    zone: Option<&'c dyn exec::SessionZone>,
}

impl Call<'_> {
    fn run(&self, collect: bool) -> Result<Outcome, EvalError> {
        let mut cx = Cx::new(&self.path, self.doc.clone(), self.vars.clone(), self.nvars);
        cx.throw = !self.silent;
        cx.use_tz = self.use_tz;
        cx.zone = self.zone;
        let mut items = Vec::new();
        let found = if collect { Some(&mut items) } else { None };
        let res = match cx.run(&self.path, found) {
            Ok(r) => Ok(r),
            Err(Fail::Soft) => Err(()),
            Err(Fail::Hard(e)) => return Err(e),
        };
        Ok(Outcome { items, res })
    }
}

/// None when any argument is SQL NULL (the functions are strict)
fn prepare<'c>(
    args: &[Value<'_>],
    use_tz: bool,
    zone: Option<&'c dyn exec::SessionZone>,
) -> Result<Option<Call<'c>>, EvalError> {
    if args.iter().any(|a| matches!(a, Value::Null)) {
        return Ok(None);
    }
    let doc = doc_of(&args[0])?;
    let path_text = text_of(&args[1]).ok_or_else(|| EvalError::TypeMismatch {
        detail: "jsonpath argument must be jsonpath text".into(),
    })?;
    let path = parse::parse(path_text)?;
    let vars = match args.get(2) {
        Some(v) => {
            let vars = doc_of(v)?;
            if !matches!(vars, J::Obj(_)) {
                return Err(err(
                    "22023",
                    "\"vars\" argument is not an object DETAIL: Jsonpath parameters should be encoded as key-value pairs of \"vars\" object.",
                ));
            }
            Some(vars)
        }
        None => None,
    };
    let silent = match args.get(3) {
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            return Err(EvalError::TypeMismatch {
                detail: "jsonpath silent argument must be boolean".into(),
            });
        }
        None => false,
    };
    Ok(Some(Call {
        doc,
        path,
        vars,
        nvars: 1,
        silent,
        use_tz,
        zone,
    }))
}

fn array_value(items: &[J]) -> Value<'static> {
    let mut out = String::from("[");
    for (i, v) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        v.write(&mut out);
    }
    out.push(']');
    Value::json(out)
}

fn match_result(o: &Outcome, silent: bool) -> Result<Value<'static>, EvalError> {
    match o.items.as_slice() {
        [J::Bool(b)] => Ok(Value::Bool(*b)),
        [J::Null] => Ok(Value::Null),
        _ if silent => Ok(Value::Null),
        _ => Err(err("22038", "single boolean result is expected")),
    }
}

/// the `jsonb_path_*` / `json_path_*` scalar functions and their `_tz` forms
pub(crate) fn call(
    name: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let base = name.strip_suffix("_tz").unwrap_or(name);
    let use_tz = base.len() != name.len();
    if !(2..=4).contains(&args.len()) {
        return Err(EvalError::WrongArity {
            name: String::from(name),
            types: crate::eval::functions::arg_type_list(args),
        });
    }
    let Some(c) = prepare(args, use_tz, Some(ctx))? else {
        return Ok(Value::Null);
    };
    let kind = base
        .trim_start_matches("jsonb_path_")
        .trim_start_matches("json_path_");
    let o = c.run(kind != "exists")?;
    match kind {
        "exists" => Ok(match o.res {
            Ok(r) => Value::Bool(r == Res::Ok),
            Err(()) => Value::Null,
        }),
        "match" => match_result(&o, c.silent),
        "query_first" => Ok(o
            .items
            .first()
            .map_or(Value::Null, |v| Value::json(v.text()))),
        "query_array" => Ok(array_value(&o.items)),
        _ => Ok(Value::JsonbArray(
            o.items.iter().map(|v| Some(v.text())).collect(),
        )),
    }
}

/// `jsonb_path_query[_tz]` as a set-returning function: one jsonb per item
pub(crate) fn query_rows(
    args: &[Value<'_>],
    use_tz: bool,
    ctx: &EvalContext<'_>,
) -> Result<Vec<Value<'static>>, EvalError> {
    let Some(c) = prepare(args, use_tz, Some(ctx))? else {
        return Ok(Vec::new());
    };
    Ok(c.run(true)?
        .items
        .iter()
        .map(|v| Value::json(v.text()))
        .collect())
}

fn operator_call(doc: &Value<'_>, path: &Value<'_>) -> Result<Option<Call<'static>>, EvalError> {
    let Some(mut c) = prepare(&[doc.clone(), path.clone()], false, None)? else {
        return Ok(None);
    };
    c.silent = true;
    c.nvars = 0;
    Ok(Some(c))
}

/// `jsonb @? jsonpath`
pub(crate) fn exists_op(doc: &Value<'_>, path: &Value<'_>) -> Result<Value<'static>, EvalError> {
    let Some(c) = operator_call(doc, path)? else {
        return Ok(Value::Null);
    };
    Ok(match c.run(false)?.res {
        Ok(r) => Value::Bool(r == Res::Ok),
        Err(()) => Value::Null,
    })
}

/// `jsonb @@ jsonpath`
pub(crate) fn match_op(doc: &Value<'_>, path: &Value<'_>) -> Result<Value<'static>, EvalError> {
    let Some(c) = operator_call(doc, path)? else {
        return Ok(Value::Null);
    };
    match_result(&c.run(true)?, true)
}

/// a SQL/JSON query function's path over `root`: its items, or the error it
/// raised while it ran; a malformed path and an unknown variable are raised
pub(crate) fn sqljson_items(
    root: &JsonValue,
    path: &str,
    vars: Option<&JsonValue>,
) -> Result<Result<Vec<JsonValue>, EvalError>, EvalError> {
    let c = Call {
        doc: J::from_json(root),
        path: parse::parse(path)?,
        vars: vars.map(J::from_json),
        nvars: 1,
        silent: false,
        use_tz: false,
        zone: None,
    };
    match c.run(true) {
        Ok(o) => Ok(Ok(o.items.iter().map(J::to_json).collect())),
        Err(EvalError::Raised { sqlstate, message }) if sqlstate == "42704" => {
            Err(EvalError::Raised { sqlstate, message })
        }
        Err(e) => Ok(Err(e)),
    }
}

/// a JSON_TABLE row or column path over an already parsed document
pub(crate) fn table_path(
    root: &JsonValue,
    path: &str,
    vars: Option<&JsonValue>,
) -> Result<Vec<JsonValue>, EvalError> {
    let c = Call {
        doc: J::from_json(root),
        path: parse::parse(path)?,
        vars: vars.map(J::from_json),
        nvars: 1,
        silent: false,
        use_tz: false,
        zone: None,
    };
    Ok(c.run(true)?.items.iter().map(J::to_json).collect())
}
