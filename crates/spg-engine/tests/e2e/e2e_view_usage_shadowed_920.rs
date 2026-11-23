//! 9.2.0 — `information_schema.view_column_usage` looked a view's relation
//! up by its bare name, so a temporary table of the same name took its
//! place and only the columns both shared were listed. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_views_columns_are_its_own_relations_under_a_temporary_namesake() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE a (id int PRIMARY KEY, v text)",
        "CREATE VIEW pv AS SELECT id, v FROM public.a",
        "CREATE TEMP TABLE a (id int PRIMARY KEY, w int)",
    ] {
        e.execute(sql).unwrap();
    }
    assert_eq!(
        run(
            &mut e,
            "SELECT table_name, column_name FROM information_schema.view_column_usage \
             WHERE view_name = 'pv' ORDER BY 2"
        ),
        "a|id\na|v"
    );
}
