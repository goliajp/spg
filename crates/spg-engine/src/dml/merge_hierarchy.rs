//! MERGE into a partitioned table or an inheritance parent: its rows are
//! its partitions' and children's. A target row is matched in the table it
//! lives in, and a source row that matched none of them takes the NOT
//! MATCHED clauses through the parent, all read as of the statement's
//! start. The rows a partition held were never matched before.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{MergeMatched, MergeStatement};

use super::merge_stats::{MergeProfile, MergeResult, MergeStage, MergeStageKind, MergeStats};
use crate::{CancelToken, Engine, EngineError, QueryResult};

/// The source rows no target row matched, as they were read.
const HELD: &str = "__spg_merge_unmatched";

/// The tables whose own rows are the target's: the parent itself, which
/// a partitioned table holds none in, and its children.
fn holders(cat: &spg_storage::Catalog, target: &str) -> Vec<String> {
    if crate::partition::is_partition_parent(cat, target) {
        return crate::partition::children_of_parent(cat, target);
    }
    let mut out = alloc::vec![String::from(target)];
    out.extend(crate::partition::inheritance_descendants(cat, target));
    out
}

impl Engine {
    /// `None` when the target has no children to read.
    pub(super) fn merge_into_hierarchy(
        &mut self,
        stmt: &MergeStatement,
        cancel: CancelToken<'_>,
        profile: MergeProfile,
    ) -> Result<Option<MergeResult>, EngineError> {
        let cat = self.active_catalog();
        let key = self.relation_key(&stmt.target);
        let parent = crate::partition::is_partition_parent(cat, &key);
        if !parent && !crate::partition::has_inheritance_children(cat, &key) {
            return Ok(None);
        }
        let shown = String::from(stmt.target_name());
        let (matched, unmatched): (Vec<_>, Vec<_>) = (stmt.clauses.iter().cloned())
            .partition(|c| !matches!(c.matched, MergeMatched::NotMatched));
        let tables = holders(cat, &key);
        let unmatched_source = self.unmatched_source(stmt, &shown)?;
        // read before any of the statement's writes, kept as it was read
        let held = spg_sql::ast::Cte {
            name: String::from(HELD),
            body: spg_sql::ast::CteBody::Select(unmatched_source),
            recursive: false,
            column_overrides: Vec::new(),
            search: None,
            cycle: None,
            view: None,
            materialized: None,
        };
        let ctes = if unmatched.is_empty() {
            Vec::new()
        } else {
            alloc::vec![held]
        };
        self.reading_as_of_now(true, |e| {
            e.install_cte_temps_then(&ctes, |e| {
                let mut out = Merged {
                    stats: MergeStats {
                        // an insert-only hierarchy never produces its matched pairs
                        candidates: (!matched.is_empty()).then_some(0),
                        stages: match profile {
                            MergeProfile::Off => None,
                            MergeProfile::Stages => Some(Vec::new()),
                        },
                        ..MergeStats::default()
                    },
                    ..Merged::default()
                };
                if !matched.is_empty() {
                    for table in tables {
                        // a partition partitioned in turn reads its own partitions
                        let nested = table != key
                            && crate::partition::is_partition_parent(e.active_catalog(), &table);
                        let mut one = stmt.clone();
                        one.target = crate::bind_names::exact_name(e.active_catalog(), &table);
                        one.target_alias = Some(shown.clone());
                        one.clauses = matched.clone();
                        let part = if nested {
                            e.merge_into_hierarchy(&one, cancel, profile)?
                        } else {
                            None
                        };
                        let r = match part {
                            Some(r) => r,
                            None => e.merge_into_partition(&one, parent, cancel, profile)?,
                        };
                        out.add(&one, MergeStageKind::Member, r);
                    }
                }
                if !unmatched.is_empty() {
                    let mut rest = stmt.clone();
                    rest.target_alias = Some(shown.clone());
                    rest.clauses = unmatched;
                    rest.source_select = None;
                    rest.source = String::from(HELD);
                    rest.source_alias = Some(String::from(stmt.source_name()));
                    rest.source_column_aliases = Vec::new();
                    let result =
                        e.exec_merge_filtered(&rest, None, None, cancel, MergeProfile::Off)?;
                    out.add(&rest, MergeStageKind::Unmatched, result);
                }
                Ok(out.finish())
            })
        })
        .map(Some)
    }

    /// The MERGE into one of the target's tables; a partition's rows an
    /// UPDATE gave another partition's key move there afterwards.
    fn merge_into_partition(
        &mut self,
        one: &MergeStatement,
        partitioned: bool,
        cancel: CancelToken<'_>,
        profile: MergeProfile,
    ) -> Result<MergeResult, EngineError> {
        if !partitioned {
            return self.exec_merge_filtered(one, None, None, cancel, profile);
        }
        let key = self.relation_key(&one.target);
        let outer = self.sess_mut().merge_moves_from.replace(key);
        let r = self.exec_merge_filtered(one, None, None, cancel, profile);
        self.sess_mut().merge_moves_from = outer;
        let r = r?;
        // what this statement wrote is read, not its start
        self.reading_latest(|e| e.move_misplaced_rows(&one.target))?;
        Ok(r)
    }

    /// Move the rows of partition `table` its bound no longer takes to the
    /// partition of its root that does.
    fn move_misplaced_rows(&mut self, table: &str) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let Some(t) = cat.get(table) else {
            return Ok(());
        };
        let snap = self.current_snapshot();
        let misplaced: Vec<usize> = (t.scan_visible(&snap))
            .filter(|(_, r)| {
                crate::partition::refuse_misplaced_rows(
                    cat,
                    table,
                    core::slice::from_ref(&r.values),
                )
                .is_err()
            })
            .map(|(p, _)| p)
            .collect();
        if misplaced.is_empty() {
            return Ok(());
        }
        let Some(root) = crate::partition_walks::root_key(cat, &t.schema().name) else {
            return Ok(());
        };
        let tids: Vec<String> = misplaced
            .iter()
            .map(|p| alloc::format!("'(0,{})'", p + 1))
            .collect();
        let key = crate::bind_names::key_sql(&t.schema().name);
        let sql = alloc::format!(
            "WITH moved AS (DELETE FROM ONLY {key} WHERE ctid IN ({}) RETURNING *) \
             INSERT INTO {} SELECT * FROM moved",
            tids.join(", "),
            crate::bind_names::key_sql(&root)
        );
        let stmt = spg_sql::parser::parse_statement(&sql).map_err(EngineError::Parse)?;
        self.run_inside(|e| e.dispatch_stmt_inner(stmt, CancelToken::none()))
            .map(|_| ())
    }

    /// The source rows no row of the target matches.
    fn unmatched_source(
        &self,
        stmt: &MergeStatement,
        shown: &str,
    ) -> Result<spg_sql::ast::SelectStatement, EngineError> {
        let name = stmt.source_name();
        let source = match &stmt.source_select {
            Some(q) => {
                let cols = if stmt.source_column_aliases.is_empty() {
                    String::new()
                } else {
                    let quoted: Vec<_> = (stmt.source_column_aliases.iter())
                        .map(|c| crate::select::quote_ident_for_sql(c))
                        .collect();
                    alloc::format!("({})", quoted.join(", "))
                };
                alloc::format!(
                    "({q}) AS {}{cols}",
                    crate::select::quote_ident_for_sql(name)
                )
            }
            None => alloc::format!(
                "{} AS {}",
                crate::bind_names::relation_sql(self.active_catalog(), &stmt.source),
                crate::select::quote_ident_for_sql(name)
            ),
        };
        let sql = alloc::format!(
            "SELECT {n}.* FROM {source} WHERE NOT EXISTS (SELECT 1 FROM {} AS {} WHERE {})",
            crate::bind_names::relation_sql(self.active_catalog(), &stmt.target),
            crate::select::quote_ident_for_sql(shown),
            stmt.on,
            n = crate::select::quote_ident_for_sql(name),
        );
        crate::select::parse_select_or_corrupt(&sql)
    }
}

/// The answers of the parts, as one.
#[derive(Default)]
struct Merged {
    rows: Option<(Vec<crate::ColumnSchema>, Vec<spg_storage::Row<'static>>)>,
    stats: MergeStats,
}

impl Merged {
    fn add(
        &mut self,
        stmt: &MergeStatement,
        kind: MergeStageKind,
        (result, mut stats): MergeResult,
    ) {
        if let Some(stages) = &mut self.stats.stages {
            if let Some(nested) = stats.stages.take() {
                stages.extend(nested);
            } else if let (Some(inputs), Some(candidates)) = (stats.inputs.take(), stats.candidates)
            {
                let unmatched_side = match kind {
                    MergeStageKind::Member => MergeMatched::NotMatchedBySource,
                    MergeStageKind::Unmatched => MergeMatched::NotMatched,
                };
                stages.push(MergeStage {
                    keeps_unmatched: super::keeps_unmatched(stmt, unmatched_side),
                    target: String::from(spg_sql::namespace::bare_of(&stmt.target)),
                    join_filter: alloc::format!("{}", stmt.on),
                    kind,
                    inputs,
                    candidates,
                });
            }
        }
        self.stats.add_partition(stats);
        match result {
            QueryResult::CommandOk { .. } => {}
            QueryResult::Rows { columns, rows } => {
                self.rows
                    .get_or_insert((columns, Vec::new()))
                    .1
                    .extend(rows);
            }
        }
    }

    fn finish(self) -> MergeResult {
        let result = match self.rows {
            Some((columns, rows)) => QueryResult::Rows { columns, rows },
            None => QueryResult::CommandOk {
                affected: self.stats.affected(),
                modified_catalog: self.stats.affected() > 0,
            },
        };
        (result, self.stats)
    }
}

/// The literal a MERGE's INSERT action writes `v` with: an instant stays
/// one, where a bare literal is read in the session's zone.
pub(super) fn literal(
    v: spg_storage::Value<'static>,
    col: Option<&crate::ColumnSchema>,
) -> Result<spg_sql::ast::Expr, EngineError> {
    use spg_storage::DataType as D;
    let zoned = col
        .map(|c| c.ty)
        .filter(|t| matches!(t, D::Timestamptz | D::TimestamptzArray));
    match zoned {
        Some(_) => crate::substitute::value_to_literal_expr_typed(v, zoned),
        None => Ok(spg_sql::ast::Expr::Literal(crate::clock::value_to_literal(
            v,
        ))),
    }
}

/// A row that belongs in another partition, unless a MERGE moves it there.
pub(crate) fn refuse_misplaced(
    engine: &Engine,
    table: &str,
    rows: &[Vec<spg_storage::Value<'static>>],
) -> Result<(), EngineError> {
    if engine.sess().merge_moves_from.as_deref() == Some(table) {
        return Ok(());
    }
    crate::partition::refuse_misplaced_rows(engine.active_catalog(), table, rows)
}
