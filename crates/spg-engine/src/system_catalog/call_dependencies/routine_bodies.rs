//! What a SQL-standard routine body (`BEGIN ATOMIC` or `RETURN`) depends
//! on, as `pg_depend` has it on PostgreSQL 18.6, each edge `n`: each
//! column of a relation it reaches, or the relation alone when it reaches
//! none of its columns; each user function it calls; each user type it
//! holds a value of; the relation a regclass constant names, and the
//! column of a composite type's relation a field is selected from.
//! pg_dump orders a dump by these rows, so a table a body reads is created
//! before the function.

use alloc::collections::BTreeSet;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal, Statement};
use spg_storage::{Catalog, OidClass};

use super::{Dependency, PG_CLASS, PG_PROC};
use crate::ddl::body_collations::BodyIndex;
use crate::statement_calls::Seen;
use crate::system_catalog::function_oids::function_oid_of_key;
use crate::system_catalog::relation_oid;
use crate::system_catalog::view_rules::reads::{dml_reads, reads};

const PG_TYPE: i64 = 1247;

/// Built-in objects are numbered below this, and are pinned: nothing
/// records a dependency on them.
const FIRST_NORMAL_OID: i64 = 16384;

pub(super) fn body_dependencies(cat: &Catalog) -> Vec<Dependency> {
    let mut out = Vec::new();
    let bodies = BodyIndex::of(cat);
    for b in bodies.each(cat) {
        let me = (PG_PROC, function_oid_of_key(cat, b.key), 0);
        let mut relations = BTreeSet::new();
        let mut columns = BTreeSet::new();
        for s in b.stmts {
            let read = match s {
                Statement::Select(sel) => Some(reads(cat, sel)),
                other => dml_reads(cat, other),
            };
            if let Some(r) = read {
                relations.extend(r.relations);
                columns.extend(r.columns);
            }
            named_in_constants(cat, &mut s.clone(), &mut relations, &mut columns);
        }
        // a relation read where no column is followed is read whole
        relations.extend(b.reads.iter().filter_map(|r| relation_oid(cat, r)));
        for rel in relations {
            if !columns.iter().any(|(r, _)| *r == rel) {
                out.push((me, (PG_CLASS, rel, 0), "n"));
            }
        }
        out.extend(
            columns
                .into_iter()
                .map(|(rel, n)| (me, (PG_CLASS, rel, n), "n")),
        );
        let mut called: Vec<i64> = (b.called(cat).into_iter())
            .map(|f| {
                let key = spg_storage::function_signature_key(&f.name, &f.args_repr);
                function_oid_of_key(cat, &key)
            })
            .collect();
        called.sort_unstable();
        called.dedup();
        out.extend(called.into_iter().map(|f| (me, (PG_PROC, f, 0), "n")));
        let mut types: Vec<i64> = (b.types.iter())
            .filter_map(|(k, _)| {
                cat.oid_of(OidClass::Type, k)
                    .or_else(|| cat.row_type_oid(k))
            })
            .map(i64::from)
            .collect();
        types.sort_unstable();
        types.dedup();
        out.extend(types.into_iter().map(|t| (me, (PG_TYPE, t, 0), "n")));
    }
    out
}

/// The relations statement `s` names in a schema-qualified regclass
/// constant, a literal cast to regclass or passed for a built-in's regclass parameter
/// (`nextval('s')`, `pg_relation_size('t')`), and the columns
/// of a composite type's relation it selects a field of.
fn named_in_constants(
    cat: &Catalog,
    s: &mut Statement,
    relations: &mut BTreeSet<i64>,
    columns: &mut BTreeSet<(i64, i32)>,
) {
    let regclass = |e: &Expr| match e {
        Expr::Literal(Literal::String(rel)) => {
            // a bare name resolves on the path of whoever calls, not of the reader
            let (key, qualified) = crate::sequence::names::key_in_text(rel);
            qualified
                .then(|| crate::eval::regclass_oid_for(cat, &key, qualified))
                .flatten()
                .filter(|o| *o >= FIRST_NORMAL_OID)
        }
        _ => None,
    };
    let builtin = |name: &str| {
        !spg_sql::namespace::is_qualified(name)
            || spg_sql::namespace::schema_of(name).eq_ignore_ascii_case("pg_catalog")
    };
    crate::statement_calls::each_seen_in_statement(s, &mut |x| match x {
        Seen::Node(Expr::Cast {
            target: CastTarget::RegClass,
            expr,
        }) => relations.extend(regclass(expr)),
        // a bare call is bound to a built-in when the body is stored
        Seen::Call(name, args) if builtin(name) => {
            let bare = spg_sql::namespace::bare_of(name).to_ascii_lowercase();
            for (i, a) in args.iter().enumerate() {
                if crate::default_text::builtin_procs::takes_regclass(&bare, args.len(), i) {
                    relations.extend(regclass(a));
                }
            }
        }
        Seen::Node(Expr::FieldAccess { base, field }) => {
            let Expr::Cast {
                target: CastTarget::Named(ty),
                ..
            } = base.as_ref()
            else {
                return;
            };
            let Some(key) = cat.typename_key(ty) else {
                return;
            };
            let Some(def) = cat.composite_types().get(&key) else {
                return;
            };
            let at = def
                .fields
                .iter()
                .position(|(f, _)| f.eq_ignore_ascii_case(field));
            let rel = crate::system_catalog::user_types::composite_relation_oid(cat, &key);
            columns.extend(at.and_then(|i| i32::try_from(i + 1).ok()).map(|n| (rel, n)));
        }
        Seen::Node(_) | Seen::Call(..) => {}
    });
}
