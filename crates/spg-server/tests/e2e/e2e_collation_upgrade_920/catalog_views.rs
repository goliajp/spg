//! 9.2.0 — the catalog views that show a stored expression as text
//! (`pg_indexes.indexdef`, `pg_policies.qual`, and `information_schema`'s
//! `check_clause`, `column_default` and `generation_expression`) write the
//! collation names an older release stored (`c`, `de_DE.utf8`) as the
//! pg_collation rows they perform, as `pg_get_indexdef` and `pg_get_expr`
//! do, so a tool reading either gets names a restore accepts.
//!
//! The fixture is `stored-expressions`, described in `stored_text`.

use std::path::Path;

use crate::e2e_comments_920::copy_dir;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};
use crate::e2e_wal_quarantine_visible_920::start_logged;

#[test]
fn catalog_views_name_an_older_release_collation_by_its_row() {
    for case in ["wal", "checkpoint"] {
        let dir = unique_dir();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../xtests/upgrade-fixtures/stored-expressions")
            .join(case);
        copy_dir(&fixture, &dir);
        let (_guard, addr, _) = start_logged(&dir, &dir.join("server.log"), &[]);
        let mut s = connect(&addr);
        assert_eq!(
            ok(
                &mut s,
                "SELECT indexdef FROM pg_indexes WHERE indexname = 'k_part'"
            ),
            [
                "CREATE INDEX k_part ON public.k USING btree (id) WHERE ((a COLLATE \"de-DE-x-icu\") > 'a'::text)"
            ],
            "{case}"
        );
        assert_eq!(
            ok(
                &mut s,
                "SELECT qual FROM pg_policies WHERE policyname = 'pk'"
            ),
            ["((a COLLATE \"C\") <> 'hidden'::text)"],
            "{case}"
        );
        let texts = [
            "SELECT check_clause FROM information_schema.check_constraints WHERE constraint_name = 'k_chk'",
            "SELECT column_default FROM information_schema.columns WHERE table_name = 'k' AND column_name = 'a'",
            "SELECT generation_expression FROM information_schema.columns WHERE table_name = 'k' AND column_name = 'g'",
        ];
        for sql in texts {
            let text = ok(&mut s, sql).remove(0);
            assert!(
                text.contains("COLLATE \"C\"") && !text.contains("COLLATE c"),
                "{case}: {sql}: {text}"
            );
        }
    }
}
