//! The grouping keys a subquery of a grouped statement reads, bound to the
//! grouped row's `__grp_N` columns by where each name resolves.

use alloc::boxed::Box;
use alloc::format;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, CteBody, Expr, FromSlot, SelectItem, SelectStatement, TableRef};
use spg_storage::Catalog;

use super::Spelling;
use crate::from_names::{Item, Level, Names, Place, With};

/// A grouped statement's keys, and what a subquery needs to find them.
#[derive(Clone, Copy)]
pub(crate) struct Keys<'a> {
    pub(crate) exprs: &'a [Expr],
    pub(crate) spelling: Option<Spelling<'a>>,
    pub(crate) catalog: Option<&'a Catalog>,
    pub(crate) mysql: bool,
}

impl Keys<'_> {
    /// No keys: a subquery is left as it is.
    pub(crate) const NONE: Keys<'static> = Keys {
        exprs: &[],
        spelling: None,
        catalog: None,
        mysql: false,
    };

    /// `s`, a subquery of the grouped statement, reading each key of that
    /// statement from the grouped row.
    pub(crate) fn read_by(&self, s: &SelectStatement) -> Box<SelectStatement> {
        let mut s = Box::new(s.clone());
        if let (Some(spelling), Some(catalog)) = (self.spelling, self.catalog) {
            let mysql = self.mysql;
            let bind = Bind {
                keys: self.exprs,
                spelling,
                names: Names { catalog, mysql },
            };
            bind.select(&mut s, Place::default());
        }
        s
    }
}

struct Bind<'a> {
    keys: &'a [Expr],
    spelling: Spelling<'a>,
    names: Names<'a>,
}

impl Bind<'_> {
    fn select(&self, s: &mut SelectStatement, at: Place<'_>) {
        let queries = &self.names.with(&s.ctes, at.with);
        for (i, cte) in s.ctes.iter_mut().enumerate() {
            let seen = if cte.recursive { queries.len() } else { i };
            let with = Some(&With {
                queries: &queries[..seen],
                outer: at.with,
            });
            if let CteBody::Select(body) = &mut cte.body {
                self.select(body, Place { with, ..at });
            }
        }
        let outer = Place {
            with: Some(&With {
                queries,
                outer: at.with,
            }),
            ..at
        };
        let from = &self.from(s, outer);
        let level = Some(&Level {
            from,
            outer: at.level,
        });
        let here = Place { level, ..outer };
        self.named_by_output(s, here);
        for item in &mut s.items {
            if let SelectItem::Expr { expr, alias } = item {
                let name = alias.is_none().then(|| self.names.output(expr));
                self.expr(expr, here);
                // a bound item keeps the name it had
                *alias = alias
                    .take()
                    .or(name.filter(|n| *n != self.names.output(expr)));
            }
        }
        if let Some(e) = &mut s.where_ {
            self.expr(e, here);
        }
        for (_, peer) in &mut s.unions {
            self.select(peer, outer);
        }
    }

    /// The clauses that can name an output column of `s`: GROUP BY, ORDER BY
    /// and DISTINCT ON by its name alone, MySQL's and HAVING anywhere.
    fn named_by_output(&self, s: &mut SelectStatement, here: Place<'_>) {
        let outputs = &[self.names.outputs(&s.items)];
        let level = Some(&Level {
            from: outputs,
            outer: here.level,
        });
        let here = if self.names.mysql {
            Place { level, ..here }
        } else {
            here
        };
        let groups = s.group_by.iter_mut().flatten();
        let orders = s.order_by.iter_mut().map(|o| &mut o.expr);
        for e in groups.chain(orders).chain(&mut s.distinct_on) {
            if !matches!(e, Expr::Column(c) if self.names.supplied(c, outputs)) {
                self.expr(e, here);
            }
        }
        if let Some(e) = &mut s.having {
            self.expr(e, here);
        }
    }

    /// Binds the FROM of `s` and answers its items. A join's ON reads the
    /// items so far; an item itself only when it is LATERAL or a call.
    fn from(&self, s: &mut SelectStatement, outer: Place<'_>) -> Vec<Item> {
        let mut seen = Vec::new();
        let Some(from) = &mut s.from else {
            return seen;
        };
        seen.push(self.table(&mut from.primary, &[], outer));
        for j in &mut from.joins {
            let item = self.table(&mut j.table, &seen, outer);
            seen.push(item);
            if let Some(on) = &mut j.on {
                let level = Some(&Level {
                    from: &seen,
                    outer: outer.level,
                });
                self.expr(on, Place { level, ..outer });
            }
        }
        seen
    }

    fn table(&self, t: &mut TableRef, before: &[Item], outer: Place<'_>) -> Item {
        let item = self.names.item(t, outer.with);
        let level = Some(&Level {
            from: before,
            outer: outer.level,
        });
        let beside = Place { level, ..outer };
        let lateral = t.lateral;
        let _ = t.try_for_each_slot_mut::<()>(&mut |slot| {
            match slot {
                FromSlot::Expr(e) => self.expr(e, beside),
                FromSlot::Select(s) if lateral => self.select(s, beside),
                FromSlot::Select(s) => self.select(s, outer),
            }
            Ok(())
        });
        item
    }

    fn expr(&self, e: &mut Expr, at: Place<'_>) {
        let _ = e.for_each_node_mut::<()>(
            &mut |n| {
                if let Some(i) = self.key(n, at) {
                    *n = Expr::Column(ColumnName::bare(format!("__grp_{i}")));
                }
                Ok(())
            },
            &mut |sub| {
                self.select(sub, at);
                Ok(())
            },
        );
    }

    /// The key `n` is, when every column it reads is the grouped statement's.
    fn key(&self, n: &Expr, at: Place<'_>) -> Option<usize> {
        let fits = |k: &&Expr| core::mem::discriminant(*k) == core::mem::discriminant(n);
        self.keys.iter().find(fits)?;
        let (mut any, mut own) = (false, true);
        let mut n = n.clone();
        let _ = n.for_each_node_mut::<()>(
            &mut |n| {
                if let Expr::Column(c) = n {
                    any = true;
                    own &= !at.supplies(self.names, c);
                    *c = self.spelling.spell(c);
                }
                Ok(())
            },
            &mut |_| Ok(()),
        );
        let at = self.keys.iter().position(|k| *k == n);
        at.filter(|_| any && own)
    }
}
