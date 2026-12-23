//! A statement of a running PL/pgSQL body read again once the search path
//! reads its bare type names otherwise than when the body was parsed:
//! PostgreSQL 18.6 plans each statement when it first runs it, so a body
//! that sets `search_path` reads its later statements on the new path.
//!
//! The whole body is read again from its source by the new names, and the
//! statement run is the one at the same position there: a statement read
//! alone would lose what the blocks around it declare (a bound cursor).

mod position;

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

use spg_sql::ast::{PlPgSqlBlock, PlPgSqlStmt, PlPgSqlStmtKind, Statement};

pub(crate) use position::Position;

type Types = Vec<(String, String)>;

/// The source text of a running body, and where the body it parses to is
/// in the block run.
#[derive(Clone, Copy)]
pub(crate) enum Source<'s> {
    /// the block run is the body (a DO block, a trigger function's body)
    Whole(&'s str),
    /// the block run declares a routine's arguments around its body, its
    /// one statement
    Wrapped(&'s str),
}

/// What a live body follows its session's path by.
pub(crate) struct Follow<'a> {
    /// the shadowed names the body was parsed by
    parsed: Types,
    /// the shadowed names a statement parsed now reads by
    now: &'a dyn Fn() -> Types,
    /// which path the session reads by now: a new number each time it reads it
    generation: &'a dyn Fn() -> u64,
    /// off for a body bound when it was created
    on: Cell<bool>,
    /// the path generation the names in force were read at
    seen: Cell<u64>,
    /// the last statement may have made or dropped a type
    stale: Cell<bool>,
    /// which names are in force: 0 for `parsed`, else 1 + an index of `trees`
    in_force: Cell<usize>,
    /// which names the statements being run were parsed by, as `in_force` counts
    running: Cell<usize>,
    /// the body's source, and the address of the block it parses to
    source: RefCell<Option<(String, usize)>>,
    /// each other set of names in force so far, and the body as they read it
    trees: RefCell<Vec<(Types, Option<Rc<PlPgSqlBlock>>)>>,
}

/// A statement read again: at `position` in `tree`, else in the body run.
pub(crate) struct Again {
    tree: Option<Rc<PlPgSqlBlock>>,
    position: Position,
    names: usize,
}

impl<'a> Follow<'a> {
    pub(crate) fn new(
        parsed: Types,
        now: &'a dyn Fn() -> Types,
        generation: &'a dyn Fn() -> u64,
    ) -> Self {
        Self {
            parsed,
            now,
            seen: Cell::new(generation()),
            generation,
            on: Cell::new(true),
            stale: Cell::new(false),
            in_force: Cell::new(0),
            running: Cell::new(0),
            source: RefCell::new(None),
            trees: RefCell::new(Vec::new()),
        }
    }

    /// The body is `def`'s: one a release before 9.2.0 stored, or a
    /// SQL-standard one, keeps the names it was read by.
    pub(crate) fn body_of(&self, def: &spg_storage::FunctionDef) {
        let bound = def.older_release
            || def
                .body_form
                .is_some_and(spg_sql::ast::BodyForm::is_standard);
        self.on.set(!bound);
    }

    /// The body keeps the names it was read by.
    pub(crate) fn keep_names(&self) {
        self.on.set(false);
    }

    /// The block `run` is run, its body parsed from `source`.
    fn reads(&self, source: Source<'_>, run: &PlPgSqlBlock) {
        let (text, body) = match source {
            Source::Whole(text) => (text, Some(run)),
            Source::Wrapped(text) => (
                text,
                match run.statements.first().map(|s| &s.kind) {
                    Some(PlPgSqlStmtKind::Block(b)) => Some(&**b),
                    _ => None,
                },
            ),
        };
        *self.source.borrow_mut() =
            body.map(|b| (String::from(text), core::ptr::from_ref(b) as usize));
    }

    /// Read the names in force again when the session read its path anew
    /// or the last statement may have changed what the path reaches.
    fn look(&self, stmt: &PlPgSqlStmt) {
        let generation = (self.generation)();
        if !self.stale.replace(may_change_types(&stmt.kind)) && generation == self.seen.get() {
            return;
        }
        self.seen.set(generation);
        let now = (self.now)();
        if now == self.parsed {
            self.in_force.set(0);
            return;
        }
        let mut trees = self.trees.borrow_mut();
        let at = match trees.iter().position(|(types, _)| *types == now) {
            Some(at) => at,
            None => {
                trees.push((now, None));
                trees.len() - 1
            }
        };
        self.in_force.set(at + 1);
    }

    /// The body read by the `names`th names in force, parsed at first need.
    fn tree(&self, names: usize) -> Result<Option<Rc<PlPgSqlBlock>>, String> {
        let Some(at) = names.checked_sub(1) else {
            return Ok(None);
        };
        let mut trees = self.trees.borrow_mut();
        let (types, tree) = &mut trees[at];
        if let Some(tree) = tree {
            return Ok(Some(Rc::clone(tree)));
        }
        let source = self.source.borrow();
        let Some((text, _)) = source.as_ref() else {
            return Err(String::from(
                "a body without its source cannot be read again",
            ));
        };
        let read = spg_sql::parse_function_body_reading(text, types).map_err(|e| e.message)?;
        Ok(Some(Rc::clone(tree.insert(Rc::new(read)))))
    }

    /// The body `run` runs, as its source parsed.
    fn body<'r>(&self, run: &'r PlPgSqlBlock) -> Result<&'r PlPgSqlBlock, String> {
        let at = self.source.borrow().as_ref().map(|(_, at)| *at);
        let is_it = |b: &PlPgSqlBlock| at == Some(core::ptr::from_ref(b) as usize);
        if is_it(run) {
            return Ok(run);
        }
        match run.statements.first().map(|s| &s.kind) {
            Some(PlPgSqlStmtKind::Block(b)) if is_it(b) => Ok(b),
            _ => Err(String::from(
                "a body without its source cannot be read again",
            )),
        }
    }

    /// `stmt`, a statement of the body `run` runs, at its position in the
    /// body as the names in force read it, when it was parsed by others.
    /// A body that does not read again in the same shape is an error, not
    /// a run of what the other names parsed.
    fn again(&self, run: &PlPgSqlBlock, stmt: &PlPgSqlStmt) -> Result<Option<Again>, String> {
        if !self.on.get() {
            return Ok(None);
        }
        self.look(stmt);
        let (from, to) = (self.running.get(), self.in_force.get());
        if from == to {
            return Ok(None);
        }
        let body = self.body(run)?;
        // the block that declares a routine's arguments is not of the body
        if matches!(&stmt.kind, PlPgSqlStmtKind::Block(b) if core::ptr::eq(&raw const **b, body)) {
            return Ok(None);
        }
        let from_tree = self.tree(from)?;
        let from_body = from_tree.as_deref().unwrap_or(body);
        let Some(position) = position::find(from_body, stmt) else {
            return Err(String::from("a statement is not where its body has it"));
        };
        let tree = self.tree(to)?;
        position::same_shape(from_body, tree.as_deref().unwrap_or(body), &position)?;
        Ok(Some(Again {
            tree,
            position,
            names: to,
        }))
    }
}

impl Again {
    /// The statement read again, in the body `run` runs.
    pub(super) fn stmt<'s>(&'s self, body: &'s PlPgSqlBlock) -> Option<&'s PlPgSqlStmt> {
        position::at(self.tree.as_deref().unwrap_or(body), &self.position)
    }
}

/// [`Follow::again`] for the body `trace` is in, `run` the block it runs;
/// the statement read again, the body it is in, and a guard under which it
/// and those it holds run as read by the names in force.
pub(super) fn again<'t, 'r>(
    trace: Option<&'t super::Trace<'_>>,
    run: &'r PlPgSqlBlock,
    stmt: &PlPgSqlStmt,
    function: &str,
) -> Result<Option<(Again, &'r PlPgSqlBlock, Running<'t>)>, super::TriggerError> {
    let Some(follow) = trace.and_then(|t| t.follow) else {
        return Ok(None);
    };
    let failed = |detail| super::TriggerError::UnparseableBody {
        function: function.into(),
        detail,
    };
    let Some(again) = follow.again(run, stmt).map_err(failed)? else {
        return Ok(None);
    };
    let body = follow.body(run).map_err(failed)?;
    let before = follow.running.replace(again.names);
    Ok(Some((again, body, Running(&follow.running, before))))
}

impl<'a> super::Trace<'a> {
    /// The body being run is `def`'s.
    pub(crate) fn body_of(&self, def: &spg_storage::FunctionDef) {
        if let Some(follow) = self.follow {
            follow.body_of(def);
        }
    }

    /// The body was read by `names` and is not run live: its path cannot
    /// move while it runs, so its dynamic SQL reads by them too.
    pub(crate) fn reading(
        self,
        names: &'a [(String, String)],
        refuse: &'a super::diagnostics::TwoPositions<'a>,
    ) -> Self {
        Self {
            names: Some(names),
            two_positions: Some(refuse),
            ..self
        }
    }

    /// The block `run` is run, its body parsed from `source`.
    pub(crate) fn reads(&self, source: Source<'_>, run: &PlPgSqlBlock) {
        if let Some(follow) = self.follow {
            follow.reads(source, run);
        }
    }
}

/// The shadowed names the text of an EXECUTE in the body `trace` is in
/// reads by: a client's statement, read on the path of the moment, which
/// is the session's now in a live body and the one the body was read by
/// otherwise.
pub(super) fn dynamic_types(trace: Option<&super::Trace<'_>>) -> Types {
    match trace {
        Some(super::Trace {
            follow: Some(f), ..
        }) => (f.now)(),
        Some(super::Trace {
            names: Some(names), ..
        }) => names.to_vec(),
        _ => Vec::new(),
    }
}

pub(super) struct Running<'t>(&'t Cell<usize>, usize);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.set(self.1);
    }
}

/// Whether running a statement of this kind can make, drop or rename a type.
fn may_change_types(kind: &PlPgSqlStmtKind) -> bool {
    use PlPgSqlStmtKind as K;
    match kind {
        K::EmbeddedSql(s) => !matches!(
            **s,
            Statement::Select(_)
                | Statement::Insert(_)
                | Statement::Update(_)
                | Statement::Delete(_)
                | Statement::Merge(_)
        ),
        K::ExecuteDynamic { .. } => true,
        _ => false,
    }
}
