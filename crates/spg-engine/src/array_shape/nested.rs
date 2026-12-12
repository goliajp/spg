//! An array's text as its shape and its elements: the `[lo:hi]` bounds it
//! may open with, and the nested braces of more than one dimension
//! (`{{1,2},{3,4}}`) read into their lengths and the one-dimensional text
//! of their elements in row-major order, which the element type's array
//! reads. The same shape written back around an array's elements.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::ArrayDim;

pub(crate) enum LiteralShape {
    ExplicitBounds,
    NestedBraces,
}

/// The array input error which has no literal in its primary message.
pub fn dimension_input_error(text: &str) -> Option<&'static str> {
    matches!(parse(text, LiteralShape::NestedBraces), Some(Err(detail)) if detail == TOO_DEEP)
        .then_some(TOO_DEEP)
}

/// `text`'s shape and the one-dimensional text of its elements, or `None`
/// for a plain array of one dimension from 1.
pub(super) fn parse(
    text: &str,
    literal_shape: LiteralShape,
) -> Option<Result<(Vec<ArrayDim>, String), String>> {
    let (bounds, body) = match split_dims(text) {
        Some(Ok((dims, body))) => (Some(dims), body),
        Some(Err(e)) => return Some(Err(e)),
        None => (None, text.trim_start()),
    };
    if bounds.is_none() && matches!(literal_shape, LiteralShape::ExplicitBounds) {
        return None;
    }
    let read = match nested(body) {
        Err(Refused::Ragged) => {
            return Some(Err(super::malformed(
                text,
                "Multidimensional arrays must have sub-arrays with matching dimensions.",
            )));
        }
        Err(Refused::TooDeep) => {
            return Some(Err(String::from(TOO_DEEP)));
        }
        Ok(read) => read,
    };
    match (bounds, read) {
        (None, None) => None,
        (Some(dims), None) => Some(Ok((dims, String::from(body)))),
        (None, Some((lens, flat))) => Some(Ok((lens.iter().map(|&n| (1, n)).collect(), flat))),
        (Some(dims), Some((lens, flat))) => {
            Some(if dims.iter().map(|&(_, n)| n).eq(lens.iter().copied()) {
                Ok((dims, flat))
            } else {
                Err(super::malformed(
                    text,
                    "Specified array dimensions do not match array contents.",
                ))
            })
        }
    }
}

enum Node {
    List(Vec<Node>),
    Elem(String),
}

enum Refused {
    Ragged,
    TooDeep,
}

/// The most dimensions an array has; a reader goes no deeper.
pub(crate) const MAX_DIMS: usize = 6;
pub(crate) const TOO_DEEP: &str = "number of array dimensions exceeds the maximum allowed (6)";

/// The lengths and row-major element text of nested braces; `None` for
/// one level, which a plain array reads with its own errors.
fn nested(body: &str) -> Result<Option<(Vec<u32>, String)>, Refused> {
    let mut chars = body.char_indices().peekable();
    let Some(Node::List(top)) = node(body, &mut chars, 0)? else {
        return Ok(None);
    };
    if chars.any(|(_, c)| !c.is_whitespace()) || !top.iter().any(|n| matches!(n, Node::List(_))) {
        return Ok(None);
    }
    let lens = shape(&top).ok_or(Refused::Ragged)?;
    let mut leaves = Vec::new();
    collect(&top, &mut leaves);
    Ok(Some((lens, format!("{{{}}}", leaves.join(",")))))
}

type Chars<'a> = core::iter::Peekable<core::str::CharIndices<'a>>;

/// One `{…}` or element, `depth` lists deep; `None` where the text is not one.
fn node(body: &str, chars: &mut Chars<'_>, depth: usize) -> Result<Option<Node>, Refused> {
    skip_space(chars);
    if chars.peek().is_some_and(|c| c.1 != '{') {
        return Ok(element(body, chars).map(Node::Elem));
    }
    if chars.next().is_none() {
        return Ok(None);
    }
    if depth == MAX_DIMS {
        return Err(Refused::TooDeep);
    }
    let mut items = Vec::new();
    skip_space(chars);
    if chars.next_if(|c| c.1 == '}').is_some() {
        return Ok(Some(Node::List(items)));
    }
    loop {
        let Some(item) = node(body, chars, depth + 1)? else {
            return Ok(None);
        };
        items.push(item);
        skip_space(chars);
        match chars.next() {
            Some((_, ',')) => {}
            Some((_, '}')) => return Ok(Some(Node::List(items))),
            _ => return Ok(None),
        }
    }
}

/// An element as written, quotes and escapes kept for the element reader.
fn element(body: &str, chars: &mut Chars<'_>) -> Option<String> {
    let start = chars.peek()?.0;
    let mut end = start;
    let mut quoted = false;
    while let Some(&(i, c)) = chars.peek() {
        if !quoted && matches!(c, ',' | '}' | '{') {
            break;
        }
        chars.next();
        end = i + c.len_utf8();
        match c {
            '"' => quoted = !quoted,
            '\\' => {
                if let Some((j, e)) = chars.next() {
                    end = j + e.len_utf8();
                }
            }
            _ => {}
        }
    }
    let raw = body[start..end].trim();
    (!raw.is_empty()).then(|| String::from(raw))
}

fn skip_space(chars: &mut Chars<'_>) {
    while chars.next_if(|&(_, c)| c.is_whitespace()).is_some() {}
}

/// The lengths of a rectangular list, outermost first.
fn shape(items: &[Node]) -> Option<Vec<u32>> {
    let n = u32::try_from(items.len()).ok()?;
    let mut inner: Option<Vec<u32>> = None;
    for item in items {
        let here = match item {
            Node::Elem(_) => Vec::new(),
            Node::List(l) => shape(l)?,
        };
        match &inner {
            None => inner = Some(here),
            Some(prev) if *prev == here => {}
            Some(_) => return None,
        }
    }
    let mut lens = alloc::vec![n];
    lens.extend(inner.unwrap_or_default());
    Some(lens)
}

fn collect(items: &[Node], out: &mut Vec<String>) {
    for item in items {
        match item {
            Node::Elem(e) => out.push(e.clone()),
            Node::List(l) => collect(l, out),
        }
    }
}

/// `flat`, a one-dimensional array's text, regrouped into `lens`.
pub(super) fn render(lens: &[u32], flat: &str) -> String {
    let inner = flat
        .strip_prefix('{')
        .and_then(|f| f.strip_suffix('}'))
        .unwrap_or(flat);
    let mut elems = Vec::new();
    let (mut start, mut quoted, mut escaped) = (0, false, false);
    for (i, c) in inner.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => quoted = !quoted,
            ',' if !quoted => {
                elems.push(&inner[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    elems.push(&inner[start..]);
    let mut out = String::new();
    group(lens, &elems, &mut out);
    out
}

fn group(lens: &[u32], elems: &[&str], out: &mut String) {
    out.push('{');
    match lens {
        [] | [_] => out.push_str(&elems.join(",")),
        [n, rest @ ..] => {
            let step = elems.len() / (*n as usize).max(1);
            for (k, chunk) in elems.chunks(step.max(1)).enumerate() {
                if k > 0 {
                    out.push(',');
                }
                group(rest, chunk, out);
            }
        }
    }
    out.push('}');
}

/// The dimensions `text` opens with and the contents after the `=`;
/// `None` when it opens with none.
fn split_dims(text: &str) -> Option<Result<(Vec<ArrayDim>, &str), String>> {
    let mut t = text.trim_start();
    if !t.starts_with('[') {
        return None;
    }
    let mut dims = Vec::new();
    Some(loop {
        let Some(rest) = t.strip_prefix('[') else {
            break match t.trim_start().strip_prefix('=') {
                None => Err(super::malformed(
                    text,
                    "Missing \"=\" after array dimensions.",
                )),
                Some(body) if !body.trim_start().starts_with('{') => Err(super::malformed(
                    text,
                    "Array contents must start with \"{\".",
                )),
                Some(body) => Ok((dims, body.trim_start())),
            };
        };
        if dims.len() == MAX_DIMS {
            break Err(String::from(TOO_DEEP));
        }
        let (first, rest) = bound(rest);
        let Some(first) = first else {
            break Err(super::malformed(
                text,
                "\"[\" must introduce explicitly-specified array dimensions.",
            ));
        };
        let (lower, upper, rest) = match rest.strip_prefix(':') {
            Some(after) => match bound(after) {
                (Some(upper), rest) => (first, upper, rest),
                (None, _) => break Err(super::malformed(text, "Missing array dimension value.")),
            },
            None => (Ok(1), first, rest),
        };
        let (Ok(lower), Ok(upper)) = (lower, upper) else {
            break Err(String::from("array bound is out of integer range"));
        };
        let Some(after) = rest.strip_prefix(']') else {
            break Err(super::malformed(
                text,
                "Missing \"]\" after array dimensions.",
            ));
        };
        if upper < lower {
            break Err(String::from("upper bound cannot be less than lower bound"));
        }
        if upper == i32::MAX {
            break Err(format!("array upper bound is too large: {upper}"));
        }
        dims.push((lower, (i64::from(upper) - i64::from(lower) + 1) as u32));
        t = after;
    })
}

/// A signed integer at the start of `s`, `Err` past i32, and what follows it.
fn bound(s: &str) -> (Option<Result<i32, ()>>, &str) {
    let sign = usize::from(s.starts_with(['-', '+']));
    let digits = s[sign..].bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return (None, s);
    }
    let end = sign + digits;
    (Some(s[..end].parse::<i32>().map_err(|_| ())), &s[end..])
}
