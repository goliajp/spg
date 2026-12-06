//! An exclusion constraint's backing index in the catalogs read by pg_dump.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, q, unique_dir};

#[test]
fn exclusion_indexes_are_linked_to_their_constraints() {
    let dir = unique_dir();
    let (child, mut session) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut session,
        "create table qe (r int4range, exclude using gist (r with &&))",
    );
    ok(&mut session, "create table qde (r int4range)");
    ok(
        &mut session,
        "alter table qde add constraint no_overlap exclude using gist (r with &&) deferrable initially deferred",
    );
    let rows = q(
        &mut session,
        "select c.conname, c.conindid <> 0, cl.relname, am.amname, i.indisexclusion,
                i.indisunique, i.indimmediate, i.indkey, tab.relhasindex,
                exists(select 1 from pg_depend d where d.classid = 1259 and d.objid = i.indexrelid
                        and d.refclassid = 2606 and d.refobjid = c.oid and d.objsubid = 0
                        and d.refobjsubid = 0 and d.deptype = 'i')
         from pg_constraint c
         join pg_class tab on tab.oid = c.conrelid
         left join pg_index i on i.indexrelid = c.conindid
         left join pg_class cl on cl.oid = i.indexrelid
         left join pg_am am on am.oid = cl.relam
         where c.conname in ('qe_r_excl', 'no_overlap') order by c.conname",
    )
    .unwrap();
    assert_eq!(
        rows,
        [
            "no_overlap|t|no_overlap|gist|t|f|f|1|t|t",
            "qe_r_excl|t|qe_r_excl|gist|t|f|t|1|t|t",
        ]
    );
    ok(&mut session, "drop table qde");
    let rows = q(
        &mut session,
        "select count(*) from pg_class where relname = 'no_overlap'",
    )
    .unwrap();
    assert_eq!(rows, ["0"]);
}
