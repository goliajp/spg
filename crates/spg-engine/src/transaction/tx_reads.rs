//! What a SERIALIZABLE transaction has read, kept by the keys its
//! neighbours' writes are kept by.
//! When publishing an implicit writer, take the open transaction registry
//! before the commit log so transactions cannot disappear between the two.

use alloc::boxed::Box;
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;
use core::convert::Infallible;

use spg_sql::ast::{Cte, CteBody, Expr, IsolationLevel, Statement};
use spg_storage::Catalog;

use crate::qualify::{for_each_cte_scope, for_each_relation_ref};
use crate::{Engine, TxId, TxState};

/// A relation as a statement names it, and whether it wrote the schema.
type Named = (String, bool);

#[derive(Debug)]
pub(crate) struct ImplicitDependencies {
    reads: BTreeSet<String>,
    writes: BTreeSet<String>,
}

impl Engine {
    /// 9.2.0 — record what other connections may read of `tx_id` (see
    /// `shared::TxSummary`); again whenever its isolation, access mode or held snapshot changes.
    pub(crate) fn publish_tx(&self, tx_id: TxId) {
        let Some(st) = self.tx_catalogs.get(&tx_id) else {
            return;
        };
        let summary = crate::shared::TxSummary {
            serializable_rw: st.isolation == spg_sql::ast::IsolationLevel::Serializable
                && !st.read_only,
            snapshot_version: st.cached_snapshot.as_ref().map(|s| s.version),
            xact_start_us: st.xact_start_micros,
        };
        self.shared.open_txs.lock().insert(tx_id, summary);
    }

    /// 9.2.0 — end `tx_id`'s slot: its state, and its entry among the
    /// open transactions other connections see. Every end of a transaction goes through here.
    pub(crate) fn remove_tx_state(&mut self, tx_id: TxId) -> Option<TxState> {
        self.shared.open_txs.lock().remove(&tx_id);
        self.shared
            .commits
            .lock()
            .implicit_dependencies
            .remove(&tx_id);
        self.forget_exported_snapshots(tx_id);
        self.tx_catalogs.remove(&tx_id)
    }

    /// The read/write antidependency Snapshot Isolation cannot see.
    ///
    /// PG's message, measured: `could not serialize access due to read/write dependencies among
    /// transactions`, with a DETAIL naming the pivot and the HINT `The transaction might succeed if
    /// retried.` The message is PG's word for word — a client may match it — and the DETAIL says
    /// what SPG found: its check is coarser than PG's pivot analysis (it aborts on the
    /// antidependency itself), so it does not borrow a reason code it did not compute.
    pub(super) fn serializable_read_conflict(&self, tx_id: crate::TxId) -> Option<String> {
        let st = self.tx_catalogs.get(&tx_id)?;
        let floor = st.begin_commit_seq;
        // checked and, if it passes, stamped under one lock: a COMMIT on
        // another handle checks between the two otherwise
        let mut commits = self.shared.commits.lock();
        let written = st.written_tables();
        // only a SERIALIZABLE transaction has any
        for t in &st.read_tables {
            if commits.table_last.get(t).is_some_and(|v| *v > floor)
                || commits
                    .implicit_dependencies
                    .get(&tx_id)
                    .and_then(|by_write| by_write.get(t))
                    .is_some_and(|reads| !reads.is_disjoint(&written))
            {
                return Some(alloc::format!(
                    "could not serialize access due to read/write dependencies \
                     among transactions DETAIL: Reason code: {:?} was written by \
                     a concurrent transaction after this one read it.\nHINT:  The \
                     transaction might succeed if retried.",
                    spg_sql::namespace::display_key(t)
                ));
            }
        }
        commits.stamp(&written);
        None
    }

    /// What `stmt` reads, when the open transaction is SERIALIZABLE: only that level pays for it.
    pub(crate) fn tx_reads_of(&self, stmt: &Statement) -> BTreeSet<Named> {
        let open = self.current_tx.and_then(|id| self.tx_catalogs.get(&id));
        if open.is_none_or(|st| st.isolation != IsolationLevel::Serializable) {
            return BTreeSet::new();
        }
        reads_named_by(stmt)
    }

    pub(crate) fn implicit_reads_of(&self, stmt: &Statement) -> BTreeSet<String> {
        if !self.tracks_implicit_dependencies() {
            return BTreeSet::new();
        }
        table_keys(
            self.active_catalog(),
            reads_named_by(stmt),
            self.sess().speaks_mysql,
        )
    }

    pub(crate) fn tracks_implicit_dependencies(&self) -> bool {
        self.own_open_tx().is_none()
            && self.default_isolation_level() == IsolationLevel::Serializable
            && self
                .shared
                .open_txs
                .lock()
                .values()
                .any(|tx| tx.serializable_rw)
    }

    pub(crate) fn record_implicit_reads(&mut self, reads: BTreeSet<String>) {
        let Some(version) = self.stmt_writer_version else {
            return;
        };
        if reads.is_empty() {
            return;
        }
        let writes = self
            .world
            .catalog
            .iter_tables()
            .filter(|table| table.wrote_as(version))
            .map(|table| table.schema().name.clone())
            .collect::<BTreeSet<_>>();
        if writes.is_empty() {
            return;
        }
        self.pending_implicit_dependencies = Some(ImplicitDependencies { reads, writes });
        if !self.commit_may_split {
            self.finish_implicit_dependencies(true);
        }
    }

    /// Publish the dependencies of a successful autocommit after the host accepts its WAL record.
    pub fn finish_implicit_dependencies(&mut self, committed: bool) {
        let Some(dependency) = self
            .pending_implicit_dependencies
            .take()
            .filter(|_| committed)
        else {
            return;
        };
        let running = self.shared.open_txs.lock();
        let mut commits = self.shared.commits.lock();
        for (&id, _) in running.iter().filter(|(_, tx)| tx.serializable_rw) {
            let predecessors = commits.implicit_dependencies.entry(id).or_default();
            for written in &dependency.writes {
                predecessors
                    .entry(written.clone())
                    .or_default()
                    .extend(dependency.reads.iter().cloned());
            }
        }
    }

    /// Whether an implicit writer is waiting for its log record.
    #[must_use]
    pub const fn implicit_dependencies_pending(&self) -> bool {
        self.pending_implicit_dependencies.is_some()
    }

    pub(crate) fn record_tx_reads(&mut self, names: BTreeSet<Named>) {
        let Some(tx_id) = self.current_tx else { return };
        if names.is_empty() {
            return;
        }
        let keys = table_keys(self.active_catalog(), names, self.sess().speaks_mysql);
        if let Some(st) = self.tx_catalogs.get_mut(&tx_id) {
            st.read_tables.extend(keys);
        }
    }
}

pub(crate) type ImplicitDependencyLog =
    alloc::collections::BTreeMap<TxId, alloc::collections::BTreeMap<String, BTreeSet<String>>>;

fn reads_named_by(stmt: &Statement) -> BTreeSet<Named> {
    let mut out = BTreeSet::new();
    let body = match stmt {
        Statement::Select(s) => CteBody::Select(s.clone()),
        Statement::Insert(i) => CteBody::Insert(Box::new(i.clone())),
        Statement::Update(u) => CteBody::Update(Box::new(u.clone())),
        Statement::Delete(d) => CteBody::Delete(Box::new(d.clone())),
        Statement::Merge(m) => CteBody::Merge(Box::new(m.clone())),
        _ => return out,
    };
    reads_of(body, &[], &mut out);
    out.retain(|(t, _)| !t.starts_with("__spg_"));
    out
}

/// Every relation `body` reads: in its subqueries and its WITH queries too,
/// and the target an UPDATE, DELETE or MERGE looks for its rows in.
fn reads_of(mut body: CteBody, outer: &[String], out: &mut BTreeSet<Named>) {
    let written = match &mut body {
        CteBody::Select(s) => {
            with_queries(&mut s.ctes.clone(), outer, out);
            for_each_relation_ref(s, outer, &mut |t, _| {
                out.insert((t.name.clone(), t.qualified));
            });
            return;
        }
        CteBody::Insert(i) => &mut i.ctes,
        CteBody::Update(u) => {
            out.insert((u.table.clone(), u.table_qualified));
            &mut u.ctes
        }
        CteBody::Delete(d) => {
            out.insert((d.table.clone(), d.table_qualified));
            &mut d.ctes
        }
        CteBody::Merge(m) => {
            out.insert((m.target.clone(), false));
            &mut m.ctes
        }
    };
    let scope = with_queries(&mut core::mem::take(written), outer, out);
    let mut select = |s: &mut spg_sql::ast::SelectStatement| {
        for_each_relation_ref(s, &scope, &mut |t, _| {
            out.insert((t.name.clone(), t.qualified));
        });
    };
    match &mut body {
        CteBody::Insert(i) => {
            if let Some(mut s) = i.select_source.take() {
                select(&mut s);
            }
        }
        CteBody::Merge(m) => match m.source_select.take() {
            Some(mut s) => select(&mut s),
            None if scope.contains(&m.source) => {}
            None => {
                out.insert((m.source.clone(), false));
            }
        },
        CteBody::Select(_) | CteBody::Update(_) | CteBody::Delete(_) => {}
    }
    let mut on_expr = |e: &mut Expr| {
        let Ok(()) = e.for_each_node_mut::<Infallible>(&mut |_| Ok(()), &mut |sub| {
            for_each_relation_ref(sub, &scope, &mut |t, _| {
                out.insert((t.name.clone(), t.qualified));
            });
            Ok(())
        });
        Ok(())
    };
    let order = match &mut body {
        CteBody::Update(u) => u.order_limit.take(),
        CteBody::Delete(d) => d.order_limit.take(),
        _ => None,
    };
    for o in order.into_iter().flat_map(|o| o.order_by) {
        let _: Result<(), crate::EngineError> = on_expr(&mut { o.expr });
    }
    // the callback never fails, so neither does the walk
    let _ = match &mut body {
        CteBody::Select(_) => Ok(()),
        CteBody::Insert(i) => crate::substitute::walk_insert_exprs_mut(i, &mut on_expr),
        CteBody::Update(u) => crate::substitute::walk_update_exprs_mut(u, &mut on_expr),
        CteBody::Delete(d) => crate::substitute::walk_delete_exprs_mut(d, &mut on_expr),
        CteBody::Merge(m) => crate::substitute::walk_merge_exprs_mut(m, &mut on_expr),
    };
}

/// What a statement's WITH queries read, and the names in scope after them.
fn with_queries(ctes: &mut [Cte], outer: &[String], out: &mut BTreeSet<Named>) -> Vec<String> {
    let mut scope = outer.to_vec();
    for_each_cte_scope(ctes, &mut scope, |c, seen| {
        let body = core::mem::replace(&mut c.body, CteBody::Select(Default::default()));
        reads_of(body, seen, out);
    });
    scope
}

/// The catalog keys of the tables `names` reach, a view's being those its
/// body reads. A name that is neither is nothing another transaction writes.
fn table_keys(cat: &Catalog, names: BTreeSet<Named>, mysql: bool) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut views = BTreeSet::new();
    let mut todo: Vec<Named> = names.into_iter().collect();
    while let Some((name, qualified)) = todo.pop() {
        if let Some(t) = cat.get_written(&name, qualified) {
            out.insert(t.schema().name.clone());
            continue;
        }
        let Some(view) = cat.view_written(&name, qualified) else {
            continue;
        };
        if !views.insert(view.name.clone()) {
            continue;
        }
        if let Ok(Statement::Select(mut body)) = spg_sql::parser::parse_statement(&view.body) {
            crate::view_database::qualify(&mut body, &view.name, cat, mysql);
            let mut reads = BTreeSet::new();
            reads_of(CteBody::Select(body), &[], &mut reads);
            todo.extend(reads);
        }
    }
    out
}
