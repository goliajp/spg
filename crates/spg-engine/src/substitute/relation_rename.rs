//! Rename a relation and its visible column qualifiers in stored SQL.

use alloc::string::String;
use spg_sql::ast::{Expr, SelectItem, SelectStatement, TableRef};
use spg_sql::namespace::bare_of;

/// 9.0.0 — rewrite every reference to the relation `old` as `new` in a
/// stored view body. `true` when something changed.
///
/// A view body is stored as text, so a rename moves the FROM item's name
/// and the qualifier of every column naming it (`ft.id`), except where
/// the name is shadowed by a CTE or an alias.
pub(crate) fn rename_relation_in_select(s: &mut SelectStatement, old: &str, new: &str) -> bool {
    let mut cx = RelationRename {
        old,
        new,
        hit: false,
        rewrite_bare_qualifier: false,
        ctes: alloc::vec::Vec::new(),
    };
    cx.walk_select(s);
    cx.hit
}

/// 9.0.0 — does this SELECT read the relation `name`?
///
/// Asked by DROP, which PostgreSQL refuses while a view depends on the
/// relation. It is the rename to the SAME name, so the two questions
/// cannot drift apart: a reference the rename would follow is exactly
/// a reference DROP must refuse, shadowing rules and all. The statement
/// is left byte-identical.
pub(crate) fn select_reads_relation(s: &mut SelectStatement, name: &str) -> bool {
    rename_relation_in_select(s, name, name)
}

/// The walk's state: the rename, and the CTE names in scope.
struct RelationRename<'a> {
    old: &'a str,
    new: &'a str,
    hit: bool,
    rewrite_bare_qualifier: bool,
    ctes: alloc::vec::Vec<String>,
}

impl RelationRename<'_> {
    fn shadowed_by_cte(&self) -> bool {
        self.ctes.iter().any(|c| c.eq_ignore_ascii_case(self.old))
    }

    fn walk_select(&mut self, s: &mut SelectStatement) {
        let outer = self.ctes.len();
        // a RECURSIVE CTE is visible inside itself, any other after it
        for i in 0..s.ctes.len() {
            let recursive = s.ctes[i].recursive;
            let name = s.ctes[i].name.clone();
            if recursive {
                self.ctes.push(name.clone());
            }
            self.walk_cte_body(&mut s.ctes[i].body);
            if !recursive {
                self.ctes.push(name);
            }
        }
        // an alias of the old name shadows it here, and so does a CTE of that
        // name unless the table is here with its schema
        let old = self.old;
        let here = |f: &dyn Fn(&spg_sql::ast::TableRef) -> bool| {
            (s.from.iter())
                .flat_map(|from| from.joins.iter().map(|j| &j.table).chain([&from.primary]))
                .any(f)
        };
        let inherited = self.rewrite_bare_qualifier;
        let bare = bare_of(old);
        let uses_old_label = |t: &TableRef| {
            t.alias
                .as_deref()
                .unwrap_or_else(|| bare_of(&t.name))
                .eq_ignore_ascii_case(bare)
        };
        let binds_rename = |t: &TableRef| {
            t.alias.is_none()
                && t.names_a_relation()
                && t.name.eq_ignore_ascii_case(old)
                && (t.qualified || !self.shadowed_by_cte())
        };
        let bare_binding = here(&binds_rename) || (inherited && !here(&uses_old_label));
        let is_old = |n: &str| n.eq_ignore_ascii_case(old);
        let aliased = here(&|t| t.alias.as_deref().is_some_and(is_old));
        let written = here(&|t| t.qualified && t.alias.is_none() && is_old(&t.name));
        let rewrite_qualifiers = !aliased && (written || !self.shadowed_by_cte());
        self.rewrite_bare_qualifier = bare_binding;
        if let Some(from) = &mut s.from {
            let mut tables: alloc::vec::Vec<&mut spg_sql::ast::TableRef> =
                alloc::vec::Vec::with_capacity(1 + from.joins.len());
            tables.push(&mut from.primary);
            for j in &mut from.joins {
                tables.push(&mut j.table);
            }
            for t in tables {
                self.walk_table_ref(t);
            }
            for j in &mut from.joins {
                if let Some(on) = &mut j.on {
                    self.walk_expr(on, rewrite_qualifiers);
                }
            }
        }
        for item in &mut s.items {
            if let SelectItem::Expr { expr, .. } = item {
                self.walk_expr(expr, rewrite_qualifiers);
            }
        }
        for e in [s.where_.as_mut(), s.having.as_mut()].into_iter().flatten() {
            self.walk_expr(e, rewrite_qualifiers);
        }
        if let Some(gs) = &mut s.group_by {
            for g in gs {
                self.walk_expr(g, rewrite_qualifiers);
            }
        }
        for o in &mut s.order_by {
            self.walk_expr(&mut o.expr, rewrite_qualifiers);
        }
        self.rewrite_bare_qualifier = inherited;
        for (_, peer) in &mut s.unions {
            self.walk_select(peer);
        }
        self.ctes.truncate(outer);
    }

    fn walk_cte_body(&mut self, body: &mut spg_sql::ast::CteBody) {
        use spg_sql::ast::CteBody as B;
        match body {
            B::Select(s) => self.walk_select(s),
            // A view body cannot hold a modifying CTE — PostgreSQL
            // refuses it and so does `exec_create_view` — so these carry
            // no relation a rename has to follow. The destructure stays
            // total rather than silent.
            B::Insert(_) | B::Update(_) | B::Delete(_) | B::Merge(_) => {}
        }
    }

    fn walk_table_ref(&mut self, t: &mut spg_sql::ast::TableRef) {
        if t.names_a_relation()
            && (t.qualified || !self.shadowed_by_cte())
            && t.name.eq_ignore_ascii_case(self.old)
        {
            t.name = String::from(self.new);
            self.hit = true;
        }
        let old = self.old;
        let new = self.new;
        let mut hit = self.hit;
        let rewrite_bare_qualifier = self.rewrite_bare_qualifier;
        let mut ctes = core::mem::take(&mut self.ctes);
        let _: Result<(), core::convert::Infallible> = t.try_for_each_slot_mut(&mut |slot| {
            let mut inner = RelationRename {
                old,
                new,
                hit,
                rewrite_bare_qualifier,
                ctes: core::mem::take(&mut ctes),
            };
            match slot {
                spg_sql::ast::FromSlot::Expr(e) => inner.walk_expr(e, false),
                spg_sql::ast::FromSlot::Select(sub) => inner.walk_select(sub),
            }
            hit = inner.hit;
            ctes = inner.ctes;
            Ok(())
        });
        self.ctes = ctes;
        self.hit = hit;
    }

    fn walk_expr(&mut self, e: &mut Expr, rewrite_qualifiers: bool) {
        match e {
            Expr::Column(c) => {
                if rewrite_qualifiers
                    && c.qualifier
                        .as_deref()
                        .is_some_and(|q| q.eq_ignore_ascii_case(self.old))
                {
                    c.qualifier = Some(String::from(self.new));
                    self.hit = true;
                } else if self.rewrite_bare_qualifier
                    && c.qualifier
                        .as_deref()
                        .is_some_and(|q| q.eq_ignore_ascii_case(bare_of(self.old)))
                {
                    c.qualifier = Some(String::from(bare_of(self.new)));
                    self.hit = true;
                }
            }
            Expr::ScalarSubquery(s) => self.walk_select(s),
            Expr::Exists { subquery, .. } => self.walk_select(subquery),
            Expr::InSubquery { expr, subquery, .. } => {
                self.walk_select(subquery);
                self.walk_expr(expr, rewrite_qualifiers);
            }
            Expr::RowInSubquery { row, subquery, .. } => {
                self.walk_select(subquery);
                for x in row {
                    self.walk_expr(x, rewrite_qualifiers);
                }
            }
            Expr::RowCmpSubquery { row, subquery, .. } => {
                self.walk_select(subquery);
                for x in row {
                    self.walk_expr(x, rewrite_qualifiers);
                }
            }
            Expr::Binary { lhs, rhs, .. } => {
                self.walk_expr(lhs, rewrite_qualifiers);
                self.walk_expr(rhs, rewrite_qualifiers);
            }
            Expr::Unary { expr, .. } | Expr::Cast { expr, .. } | Expr::IsNull { expr, .. } => {
                self.walk_expr(expr, rewrite_qualifiers);
            }
            Expr::FunctionCall { args, .. } => {
                for a in args {
                    self.walk_expr(a, rewrite_qualifiers);
                }
            }
            Expr::Case {
                operand,
                branches,
                else_branch,
            } => {
                if let Some(o) = operand {
                    self.walk_expr(o, rewrite_qualifiers);
                }
                for (c, v) in branches {
                    self.walk_expr(c, rewrite_qualifiers);
                    self.walk_expr(v, rewrite_qualifiers);
                }
                if let Some(x) = else_branch {
                    self.walk_expr(x, rewrite_qualifiers);
                }
            }
            Expr::InList { expr, list, .. } => {
                self.walk_expr(expr, rewrite_qualifiers);
                for it in list {
                    self.walk_expr(it, rewrite_qualifiers);
                }
            }
            Expr::AnyAll { expr, array, .. } => {
                self.walk_expr(expr, rewrite_qualifiers);
                self.walk_expr(array, rewrite_qualifiers);
            }
            Expr::Array(items) => {
                for it in items {
                    self.walk_expr(it, rewrite_qualifiers);
                }
            }
            Expr::ArraySubscript { target, index } => {
                self.walk_expr(target, rewrite_qualifiers);
                self.walk_expr(index, rewrite_qualifiers);
            }
            _ => {}
        }
    }
}
