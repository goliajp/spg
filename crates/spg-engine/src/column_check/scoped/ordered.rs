use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, FromClause, SelectItem, TableRef};
use spg_storage::Catalog;

use crate::ambiguity::named_by;
use crate::derived_qualifiers::Source;
use crate::eval::EvalError;
use crate::{Engine, EngineError};

use super::{ColumnSources, Sources, mysql_unknown_column};

struct OrderedBinding<'e> {
    columns: ColumnSources<'e>,
    merges: Vec<Merge>,
}

struct Merge {
    right: usize,
    natural: bool,
    using: Vec<String>,
}

enum Binding<'s, 'e> {
    Owned(OrderedBinding<'e>),
    Prefix(&'s OrderedBinding<'e>, usize),
}

pub(crate) struct OrderedScope<'s, 'e> {
    binding: Option<Binding<'s, 'e>>,
    parent: Option<&'s OrderedScope<'s, 'e>>,
}

impl<'s, 'e> OrderedScope<'s, 'e> {
    pub(crate) fn new(
        engine: &Engine,
        cat: &'e Catalog,
        target: Option<&TableRef>,
        from: Option<&FromClause>,
        parent: Option<&'s Self>,
        has_ctes: bool,
    ) -> Result<Self, EngineError> {
        let joins = || from.iter().flat_map(|f| f.joins.iter());
        let tables = target
            .into_iter()
            .chain(from.map(|f| &f.primary))
            .chain(joins().map(|j| &j.table));
        let binding = if has_ctes || (target.is_none() && from.is_none()) {
            None
        } else {
            match engine.collect_clause_sources(tables, cat, Engine::ordered_derived_columns)? {
                Sources::Known(columns) => {
                    let base = usize::from(target.is_some()) + 1;
                    let merges = joins()
                        .enumerate()
                        .filter(|(_, j)| j.natural || j.using_cols.is_some())
                        .map(|(index, j)| Merge {
                            right: base + index,
                            natural: j.natural,
                            using: j.using_cols.clone().unwrap_or_default(),
                        })
                        .collect();
                    Some(Binding::Owned(OrderedBinding { columns, merges }))
                }
                Sources::Derived | Sources::Unknown => None,
            }
        };
        Ok(Self { binding, parent })
    }

    pub(crate) fn join_prefix(&self, sources: usize) -> OrderedScope<'_, 'e> {
        let binding = self.binding.as_ref().map(|binding| {
            let (binding, available) = binding.view();
            Binding::Prefix(binding, available.min(sources))
        });
        OrderedScope {
            binding,
            parent: self.parent,
        }
    }

    pub(crate) fn check(
        &self,
        engine: &Engine,
        items: &[SelectItem],
        column: &ColumnName,
        clause: &str,
    ) -> Result<(), EngineError> {
        let mut scope = Some(self);
        let mut aliases = items;
        while let Some(level) = scope {
            let Some(binding) = &level.binding else {
                return Ok(());
            };
            let (binding, available) = binding.view();
            let sources = &binding.columns[..available];
            if let Some(qualifier) = &column.qualifier {
                if let Some((_, source)) = named_by(sources, qualifier).next() {
                    return if has(engine, source, column) {
                        Ok(())
                    } else {
                        Err(mysql_unknown_column(column, clause))
                    };
                }
            } else {
                if sources.iter().any(|(label, _)| {
                    engine.col_name_eq(label, &column.name)
                        || engine.col_name_eq(spg_sql::namespace::bare_of(label), &column.name)
                }) {
                    return Ok(());
                }
                let owners = binding.owners(engine, sources, &column.name);
                if owners > 1 {
                    let detail =
                        alloc::format!("Column '{}' in {clause} is ambiguous", column.name);
                    return Err(EngineError::At {
                        token: column.token,
                        inner: Box::new(EngineError::Eval(EvalError::TypeMismatch { detail })),
                    });
                }
                if owners != 0
                    || sources.iter().any(|(_, s)| has(engine, s, column))
                    || (clause != "field list"
                        && aliases.iter().any(|it| match it {
                            SelectItem::Expr { expr, alias } => {
                                alias.as_deref() == Some(column.name.as_str())
                                    || matches!(expr, Expr::Column(c) if c.name == column.name)
                            }
                            _ => false,
                        }))
                {
                    return Ok(());
                }
            }
            aliases = &[];
            scope = level.parent;
        }
        Err(mysql_unknown_column(column, clause))
    }
}

impl<'s, 'e> Binding<'s, 'e> {
    fn view(&self) -> (&OrderedBinding<'e>, usize) {
        match self {
            Self::Owned(binding) => (binding, binding.columns.len()),
            Self::Prefix(binding, count) => (binding, *count),
        }
    }
}

impl OrderedBinding<'_> {
    fn owners(&self, engine: &Engine, sources: &[(String, Source<'_>)], name: &str) -> usize {
        let mut owners = 0;
        let mut merges = self.merges.iter().peekable();
        for (index, (_, source)) in sources.iter().enumerate() {
            let count = engine.source_column_count(source, name);
            let merge = merges.next_if(|join| join.right == index);
            let combines = owners == 1
                && count == 1
                && merge.is_some_and(|join| {
                    join.natural || join.using.iter().any(|col| engine.col_name_eq(col, name))
                });
            if !combines {
                owners += count;
            }
        }
        owners
    }
}

fn has(engine: &Engine, source: &Source<'_>, column: &ColumnName) -> bool {
    engine.source_has(source, &column.name)
        || (source.is_table() && crate::select::is_system_column(&column.name))
}
