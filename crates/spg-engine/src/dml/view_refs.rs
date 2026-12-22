//! A statement that writes through an updatable view, read as one that
//! writes the view's base table: each name the view gives is what it
//! defines it as, and no other name of the base is reached.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CallSyntax, ColumnName, Expr, FromClause, SelectItem, SrcToken, UpdateFromSources,
};
use spg_sql::namespace::bare_of;
use spg_storage::Catalog;

use super::ViewRedirect;
use crate::EngineError;
use crate::eval::EvalError;
use crate::subquery::scope_names::Scope;
use crate::substitute::walk_select_exprs_mut;

/// The qualifier a base column has until the statement's own name for the
/// base table is known; no written name starts with this character.
const MARK: &str = "\u{1}view";

fn marked(name: &str) -> Expr {
    Expr::Column(ColumnName {
        token: SrcToken::NONE,
        qualifier: Some(MARK.into()),
        name: name.into(),
    })
}

/// Every column reference in `e`, its subqueries included.
pub(crate) fn each_column(e: &mut Expr, f: &mut dyn FnMut(&mut ColumnName)) {
    let f = core::cell::RefCell::new(f);
    let _ = e.for_each_node_mut::<EngineError>(
        &mut |n| {
            if let Expr::Column(c) = n {
                (f.borrow_mut())(c);
            }
            Ok(())
        },
        &mut |s| {
            walk_select_exprs_mut(s, &mut |x| {
                each_column(x, &mut **f.borrow_mut());
                Ok(())
            })
        },
    );
}

/// The base table's columns in `e`, read as `table`'s.
pub(super) fn name_base(e: &mut Expr, table: &str) {
    each_column(e, &mut |c| {
        if let Some(q) = c.qualifier.as_deref().and_then(|q| q.strip_prefix('\u{1}')) {
            c.qualifier = Some(String::from(if q == &MARK[1..] { table } else { q }));
        }
    });
}

/// A base column read bare, where only the base table is read.
pub(super) fn unmark(c: &mut ColumnName) {
    if c.qualifier.as_deref() == Some(MARK) {
        c.qualifier = None;
    }
}

/// What a relation's columns are, by the name it is known by.
pub(super) struct ViewRefs<'a> {
    pub(super) name: String,
    /// The relation itself, as a refusal names it.
    relation: String,
    /// Each column, and the expression over the base it is.
    pub(super) columns: Vec<(String, Expr)>,
    /// Whether a name that is none of `columns` is refused.
    pub(super) strict: bool,
    cat: &'a Catalog,
    /// The statement's FROM or USING, and the columns it has.
    pub(super) join: Option<(FromClause, BTreeSet<String>)>,
    /// A MERGE's source, whose columns its expressions read too.
    pub(super) source: Option<Scope>,
}

impl<'a> ViewRefs<'a> {
    /// A base table's own columns, for a view's definition over it.
    pub(super) fn of_base(cat: &'a Catalog, base: &str, name: &str) -> Self {
        let cols = (cat.get(base))
            .map(|t| t.schema().columns.clone())
            .unwrap_or_default();
        Self {
            name: name.into(),
            relation: base.into(),
            columns: cols
                .iter()
                .map(|c| (c.name.clone(), marked(&c.name)))
                .collect(),
            strict: false,
            cat,
            join: None,
            source: None,
        }
    }

    /// A view's; those of one that has its base's own columns are the base's.
    pub(super) fn of_view(cat: &'a Catalog, view: &str, vr: &ViewRedirect, name: &str) -> Self {
        let plain = vr.col_map.is_empty() && vr.computed.is_empty();
        if plain {
            return Self {
                relation: view.into(),
                strict: true,
                ..Self::of_base(cat, &vr.base, name)
            };
        }
        let column = |(n, b): (&String, Option<&String>)| {
            let def = || (vr.computed.iter()).find(|c| c.name == *n).map(|c| &c.def);
            let e = b.map(|b| marked(b)).or_else(|| def().cloned())?;
            Some((n.clone(), e))
        };
        let columns = if vr.view_cols.is_empty() {
            let all = vr.col_map.iter().map(|(n, b)| (n, Some(b)));
            all.filter_map(column).collect()
        } else {
            let all = vr.view_cols.iter().map(|(n, b)| (n, b.as_ref()));
            all.filter_map(column).collect()
        };
        Self {
            name: name.into(),
            relation: view.into(),
            columns,
            strict: true,
            cat,
            join: None,
            source: None,
        }
    }

    fn column(&self, name: &str) -> Option<&Expr> {
        let found = self.columns.iter().find(|(n, _)| n == name);
        found.map(|(_, e)| e)
    }

    /// The column read of `side`: the row itself, or `old`, `new`, `excluded`.
    fn read(&self, name: &str, side: Option<&str>) -> Option<Expr> {
        let mut e = self.column(name)?.clone();
        if let Some(side) = side {
            let side = alloc::format!("\u{1}{}", side.to_ascii_lowercase());
            each_column(&mut e, &mut |c| {
                if c.qualifier.as_deref() == Some(MARK) {
                    c.qualifier = Some(side.clone());
                }
            });
        }
        Some(e)
    }

    fn whole_row(&self, side: Option<&str>) -> Expr {
        let all = self.columns.iter().filter_map(|(n, _)| self.read(n, side));
        Expr::FunctionCall {
            syntax: CallSyntax::Written,
            name: "row".into(),
            args: all.collect(),
        }
    }

    fn scope(&self, s: &spg_sql::ast::SelectStatement) -> Scope {
        let mut scope = Scope::of(s, self.cat);
        if let (None, Some((from, cols))) = (&scope.names, &self.join)
            && s.from.as_ref() == Some(from)
        {
            scope.names = Some(cols.clone());
        }
        scope
    }

    /// Where a reference reads the relation: `c` as it is over the base.
    fn over_base(&self, c: &ColumnName, inner: &[Scope]) -> Result<Option<Expr>, EngineError> {
        let image = |q: &str| ["old", "new", "excluded"].contains(&q.to_ascii_lowercase().as_str());
        if let Some(q) = &c.qualifier {
            if inner.iter().any(|s| s.hides(q)) {
                return Ok(None);
            }
            let own = bare_of(q).eq_ignore_ascii_case(&self.name);
            if !own && !image(q) {
                return Ok(None);
            }
            let found = self.read(&c.name, (!own).then_some(q.as_str()));
            if found.is_none() && own && self.strict {
                return Err(EngineError::Eval(EvalError::QualifiedColumnNotFound {
                    qualifier: q.clone(),
                    column: c.name.clone(),
                    token: c.token,
                }));
            }
            return Ok(found);
        }
        let supplied = |s: &Scope| s.names.as_ref().is_none_or(|n| n.contains(&c.name));
        if inner.iter().any(|s| supplied(s) || s.hides(&c.name)) {
            return Ok(None);
        }
        let in_source = self.source.as_ref().is_some_and(|s| supplied(s));
        if let Some(e) = self.read(&c.name, None) {
            if in_source {
                let msg = alloc::format!("column reference \"{}\" is ambiguous", c.name);
                return Err(EngineError::At {
                    token: c.token,
                    inner: alloc::boxed::Box::new(EngineError::Unsupported(msg)),
                });
            }
            return Ok(Some(e));
        }
        if in_source || self.source.as_ref().is_some_and(|s| s.hides(&c.name)) {
            return Ok(None);
        }
        if c.name.eq_ignore_ascii_case(&self.name) {
            return Ok(Some(self.whole_row(None)));
        }
        if image(&c.name) {
            return Ok(Some(self.whole_row(Some(&c.name))));
        }
        if !self.strict {
            return Ok(None);
        }
        Err(EngineError::Eval(EvalError::ColumnNotFound {
            name: c.name.clone(),
            token: c.token,
        }))
    }

    /// Read `e` over the base, under the scopes of `inner`.
    pub(super) fn rewrite(&self, e: &mut Expr, inner: &[Scope]) -> Result<(), EngineError> {
        e.for_each_node_mut::<EngineError>(
            &mut |n| {
                if let Expr::Column(c) = n
                    && let Some(over) = self.over_base(c, inner)?
                {
                    *n = over;
                }
                Ok(())
            },
            &mut |s| {
                let mut within = inner.to_vec();
                within.push(self.scope(s));
                walk_select_exprs_mut(s, &mut |x| self.rewrite(x, &within))
            },
        )
    }

    /// Read `e` over the base, whose columns stay marked.
    pub(super) fn mark(&self, e: &mut Expr) -> Result<(), EngineError> {
        self.rewrite(e, &[])
    }

    pub(super) fn expr(&self, e: &mut Expr) -> Result<(), EngineError> {
        self.rewrite(e, &[])?;
        name_base(e, &self.name);
        Ok(())
    }

    pub(super) fn items(&self, items: &mut Vec<SelectItem>) -> Result<(), EngineError> {
        let mut out = Vec::with_capacity(items.len());
        for it in items.drain(..) {
            // MERGE's `*` has its source first
            if let (SelectItem::Wildcard, Some(s)) = (&it, &self.source) {
                out.extend(s.items().cloned().map(SelectItem::QualifiedWildcard));
            }
            if let (SelectItem::QualifiedWildcard(q), Some(s)) = (&it, &self.source)
                && s.hides(q)
            {
                out.push(it);
                continue;
            }
            let side = match &it {
                SelectItem::Wildcard => Some(None),
                SelectItem::QualifiedWildcard(q) if q.eq_ignore_ascii_case(&self.name) => {
                    Some(None)
                }
                SelectItem::QualifiedWildcard(q) => Some(Some(q.clone())),
                SelectItem::Expr { .. } => None,
            };
            if let Some(side) = side {
                for (n, _) in &self.columns {
                    out.extend(self.read(n, side.as_deref()).map(|expr| SelectItem::Expr {
                        expr,
                        alias: Some(n.clone()),
                    }));
                }
            } else if let SelectItem::Expr { mut expr, alias } = it {
                let alias = alias.or_else(|| spg_sql::ast::figure_column_name(&expr));
                self.rewrite(&mut expr, &[])?;
                out.push(SelectItem::Expr { expr, alias });
            }
        }
        for it in &mut out {
            if let SelectItem::Expr { expr, .. } = it {
                name_base(expr, &self.name);
            }
        }
        *items = out;
        Ok(())
    }

    /// The base's name of the column `name`, to be written.
    pub(super) fn target(&self, name: &mut String) -> Result<(), EngineError> {
        match self.column(name) {
            Some(Expr::Column(c)) => {
                name.clone_from(&c.name);
                Ok(())
            }
            Some(_) => Ok(()),
            None => Err(EngineError::Unsupported(alloc::format!(
                "column \"{name}\" of relation \"{}\" does not exist",
                bare_of(&self.relation)
            ))),
        }
    }

    pub(super) fn sources(&self, src: Option<&mut UpdateFromSources>) -> Result<(), EngineError> {
        let Some(src) = src else { return Ok(()) };
        let probe = spg_sql::ast::SelectStatement {
            from: Some(src.from.clone()),
            ..spg_sql::ast::SelectStatement::default()
        };
        if let Some(w) = &mut src.sub_where {
            self.rewrite(w, &[self.scope(&probe)])?;
            name_base(w, &self.name);
        }
        Ok(())
    }
}
