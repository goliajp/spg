//! XMLTABLE's use of XPath: a row expression selects the row nodes of a
//! document, and each column's expression runs with a row node as its
//! context node, its result read as one value.

use alloc::string::String;
use alloc::vec::Vec;

use super::axes::NRef;
use super::dom::Doc;
use super::run::{Ev, Focus, Val};
use super::{EvalError, escape, node_xml, number, parse, raised, syntax};

/// What a column's result becomes before the type's input reads it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    /// xml: nodes written out and joined, a string escaped
    Xml,
    /// a numeric type: a boolean reads as 1 or 0
    Numeric,
    Other,
}

/// A compiled XPath expression.
pub(crate) struct Path(syntax::Expr);

/// A parsed document and the row nodes its row expression selected.
pub(crate) struct Table {
    doc: Doc,
    map: Vec<(String, String)>,
    rows: Vec<NRef>,
}

fn invalid(detail: &str) -> EvalError {
    raised(
        "10608",
        alloc::format!("invalid XPath expression\nDETAIL:  {detail}"),
    )
}

fn not_created(detail: &str) -> EvalError {
    raised(
        "10608",
        alloc::format!("could not create XPath object\nDETAIL:  {detail}"),
    )
}

/// The row expression compiled; `""` is refused as PostgreSQL refuses it.
pub(crate) fn row_path(src: &str) -> Result<Path, EvalError> {
    if src.is_empty() {
        return Err(raised(
            "10608",
            String::from("row path filter must not be empty string"),
        ));
    }
    syntax::compile(src).map(Path).map_err(invalid)
}

/// A column expression compiled.
pub(crate) fn column_path(src: &str) -> Result<Path, EvalError> {
    if src.is_empty() {
        return Err(raised(
            "10608",
            String::from("column path filter must not be empty string"),
        ));
    }
    syntax::compile(src).map(Path).map_err(invalid)
}

/// `src` parsed as a document, for the namespaces `map` declares.
pub(crate) fn document(src: &str, map: Vec<(String, String)>) -> Result<Table, EvalError> {
    let doc = parse::parse(src).map_err(|detail| {
        raised(
            "2200M",
            alloc::format!("could not parse XML document\nDETAIL:  {detail}"),
        )
    })?;
    Ok(Table {
        doc,
        map,
        rows: Vec::new(),
    })
}

impl Table {
    fn ev(&self) -> Ev<'_> {
        Ev {
            doc: &self.doc,
            map: &self.map,
        }
    }

    /// Select the rows: a result that is no node set selects none.
    pub(crate) fn select(&mut self, row: &Path) -> Result<usize, EvalError> {
        let top = Focus {
            node: NRef::node(0),
            pos: 1,
            size: 1,
        };
        if let Val::Set(nodes) = self.ev().eval(&row.0, top).map_err(not_created)? {
            self.rows = nodes;
        }
        Ok(self.rows.len())
    }

    /// Row `i`'s value for `path`, as the text the column type's input
    /// reads; `None` for an empty node set.
    pub(crate) fn cell(
        &self,
        i: usize,
        path: &Path,
        target: Target,
    ) -> Result<Option<String>, EvalError> {
        let ev = self.ev();
        let focus = Focus {
            node: self.rows[i],
            pos: 1,
            size: 1,
        };
        Ok(Some(
            match ev.eval(&path.0, focus).map_err(not_created)? {
                Val::Set(nodes) if nodes.is_empty() => return Ok(None),
                Val::Set(nodes) if target == Target::Xml => {
                    nodes.into_iter().map(|n| node_xml(&ev, n)).collect()
                }
                Val::Set(nodes) if nodes.len() > 1 => {
                    return Err(raised(
                        "21000",
                        String::from("more than one value returned by column XPath expression"),
                    ));
                }
                Val::Set(nodes) => ev.string_of(nodes[0]),
                Val::Str(s) if target == Target::Xml => escape(&s),
                Val::Str(s) => s,
                Val::Bool(b) if target == Target::Numeric => {
                    String::from(if b { "1" } else { "0" })
                }
                Val::Bool(b) => String::from(if b { "true" } else { "false" }),
                Val::Num(x) => number::format(x),
            },
        ))
    }
}
