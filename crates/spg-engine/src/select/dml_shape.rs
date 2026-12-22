//! A DML statement's written clauses checked as the SELECT they read like:
//! its target and sources in FROM, its SET values and RETURNING as a select
//! list, its WHERE as the WHERE.

use alloc::string::{String, ToString};

use spg_sql::ast::{Expr, SelectItem, SelectStatement};

use super::from_columns;
use crate::{Engine, EngineError};

impl Engine {
    /// `ON CONFLICT`, checked whether or not a row conflicts: the names its
    /// target and the WHERE after it write, then DO UPDATE's SET and WHERE,
    /// which read the target and, as `excluded`, the incoming row.
    pub(super) fn validate_conflict_update(
        &self,
        ins: &spg_sql::ast::InsertStatement,
        cat: &spg_storage::Catalog,
    ) -> Result<(), EngineError> {
        let Some(clause) = ins.on_conflict.as_ref().filter(|c| !c.mysql_lowered) else {
            return Ok(());
        };
        // a release before 9.2.0 judged the clause where a row conflicted
        if crate::replay_mode::older_release() {
            return Ok(());
        }
        // the names the clause writes are analysed with the statement
        if !crate::replay_mode::active()
            && let Some(t) = cat.get_written(&ins.table, ins.table_qualified)
        {
            let known_as = ins.alias.as_deref().unwrap_or(&ins.table);
            crate::dml::conflict_resolve::conflict_names::refuse_missing_columns(
                t.schema(),
                known_as,
                clause,
            )?;
        }
        let spg_sql::ast::OnConflictAction::Update {
            assignments,
            where_,
        } = &clause.action
        else {
            return Ok(());
        };
        let described;
        let columns = match cat.get_written(&ins.table, ins.table_qualified) {
            Some(t) => &t.schema().columns,
            None => {
                described = crate::describe::describe_view_columns(cat, &ins.table);
                &described
            }
        };
        crate::dml::conflict_scope::refuse_unqualified(clause, columns)?;
        let mut primary = crate::acl::bare_table_ref(ins.table.clone());
        primary.qualified = ins.table_qualified;
        primary.alias = Some("excluded".into());
        let incoming = spg_sql::ast::FromClause {
            primary,
            joins: alloc::vec::Vec::new(),
        };
        let table = (ins.table.as_str(), ins.table_qualified);
        let target = (table, ins.alias.as_deref(), &*ins.ctes);
        let from = Some(&incoming);
        self.validate_dml_shape(target, where_.as_ref(), assignments, from, None, cat)
    }

    /// The written clauses of a DML statement checked as a SELECT over its
    /// sources. RETURNING alone also sees the target as `old` and `new`: a
    /// WHERE or SET that reads them is refused, as on PostgreSQL 18. `with`
    /// is the statement's WITH, whose names its subqueries can read.
    pub(super) fn validate_dml_shape(
        &self,
        (table, alias, with): ((&str, bool), Option<&str>, &[spg_sql::ast::Cte]),
        where_: Option<&Expr>,
        set: &[(String, Expr)],
        from: Option<&spg_sql::ast::FromClause>,
        returning: Option<&[SelectItem]>,
        cat: &spg_storage::Catalog,
    ) -> Result<(), EngineError> {
        if crate::replay_mode::older_release() {
            // a release before 9.2.0 looked up the columns a WHERE and
            // RETURNING name, both beside `old` and `new`: none of an UPDATE
            // … FROM, and of a DELETE … USING only those of RETURNING
            if from.is_some() && !set.is_empty() {
                return Ok(());
            }
            // it dropped a written `public.`, so a table of the name on the
            // search path was the one it read
            let table = match spg_sql::namespace::split_key(table.0) {
                (spg_sql::namespace::PUBLIC, bare) if cat.get_written(bare, false).is_some() => {
                    (bare, false)
                }
                _ => table,
            };
            let where_ = where_.filter(|_| from.is_none());
            let read = Some(returning.unwrap_or_default());
            let shaped = dml_shaped_select(table, alias, where_, read, &[], None);
            return self.validate_clause_columns_in(&shaped, cat);
        }
        // the WHERE's calls; a SET value may hold the marker `DEFAULT` is read as
        let calls = dml_shaped_select(table, alias, where_, None, &[], from);
        self.validate_function_names(&calls)?;
        let shaped = dml_shaped_select(table, alias, where_, None, set, from);
        let returned = returning.map(|r| dml_shaped_select(table, alias, None, Some(r), &[], from));
        for mut shaped in core::iter::once(shaped).chain(returned) {
            self.validate_clause_columns_in(&shaped, cat)?;
            self.validate_predicate_is_boolean(&shaped)?;
            shaped.ctes = with.to_vec();
            let cols = from_columns(cat, &shaped);
            crate::operand_types::check_after_from(self, &shaped, &cols, cat)?;
        }
        Ok(())
    }
}

impl Engine {
    pub(crate) fn validate_dml_predicate_relations(
        &self,
        ctes: &[spg_sql::ast::Cte],
        from: Option<&spg_sql::ast::FromClause>,
        predicate: Option<&Expr>,
        cat: &spg_storage::Catalog,
    ) -> Result<(), EngineError> {
        let mut names = self.check_dml_ctes(ctes, cat)?;
        let mut nested = alloc::vec::Vec::new();
        if let Some(from) = from {
            for table in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table))
            {
                if table.kind() == spg_sql::ast::FromItemKind::Relation
                    && !names.contains(&table.name)
                    && !self.relation_resolves(cat, &table.name)
                {
                    return Err(EngineError::Storage(
                        spg_storage::StorageError::TableNotFound {
                            name: table.name.clone(),
                        },
                    ));
                }
                super::collect_nested_selects_of_table(table, &mut nested);
            }
            for on in from.joins.iter().filter_map(|join| join.on.as_ref()) {
                super::collect_nested_selects(on, &mut nested);
            }
        }
        if let Some(predicate) = predicate {
            super::collect_nested_selects(predicate, &mut nested);
        }
        for child in nested {
            self.check_select_relations(child, cat, &mut names)?;
        }
        Ok(())
    }
}

/// A one-source SELECT with a DML statement's WHERE and RETURNING, so
/// the column check written for SELECT can read them. Nothing executes
/// it; only the reference walk looks at it.
pub(crate) fn dml_shaped_select(
    (table, qualified): (&str, bool),
    alias: Option<&str>,
    where_: Option<&Expr>,
    returning: Option<&[SelectItem]>,
    set: &[(String, Expr)],
    from: Option<&spg_sql::ast::FromClause>,
) -> SelectStatement {
    let mut primary = crate::acl::bare_table_ref(table.to_string());
    primary.qualified = qualified;
    primary.alias = alias.map(alloc::string::ToString::to_string);
    // RETURNING's `old` and `new` are the target again, as two more sources;
    // an UPDATE's SET values are read like a select list
    let mut items = returning.map(<[SelectItem]>::to_vec).unwrap_or_default();
    items.extend(set.iter().map(|(_, e)| SelectItem::Expr {
        expr: e.clone(),
        alias: None,
    }));
    let pseudo = |a: &str| spg_sql::ast::FromJoin {
        kind: spg_sql::ast::JoinKind::Cross,
        table: {
            let mut t = crate::acl::bare_table_ref(table.to_string());
            t.qualified = qualified;
            t.alias = Some(a.to_string());
            t
        },
        on: None,
        using_cols: None,
        natural: false,
        comma: false,
    };
    SelectStatement {
        from: Some(spg_sql::ast::FromClause {
            primary,
            joins: from
                .into_iter()
                .flat_map(|f| {
                    let first = spg_sql::ast::FromJoin {
                        table: f.primary.clone(),
                        ..pseudo("")
                    };
                    core::iter::once(first).chain(f.joins.iter().cloned())
                })
                .chain(
                    returning
                        .is_some()
                        .then(|| [pseudo("old"), pseudo("new")])
                        .into_iter()
                        .flatten(),
                )
                .collect(),
        }),
        items,
        where_: where_.cloned(),
        ..SelectStatement::default()
    }
}

/// The written WHERE of UPDATE … FROM / DELETE … USING beside its EXISTS
pub(super) fn written_where(
    sources: Option<&spg_sql::ast::UpdateFromSources>,
    lowered: Option<&Expr>,
) -> Option<Expr> {
    match (sources.and_then(|f| f.sub_where.clone()), lowered.cloned()) {
        (Some(a), Some(b)) => Some(Expr::Binary {
            lhs: alloc::boxed::Box::new(a),
            op: spg_sql::ast::BinOp::And,
            rhs: alloc::boxed::Box::new(b),
        }),
        (a, b) => a.or(b),
    }
}
