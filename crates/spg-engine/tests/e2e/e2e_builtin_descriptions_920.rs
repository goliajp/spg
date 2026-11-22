//! 9.2.0 — the descriptions of built-ins added to the catalogs since the
//! table was generated: 232 functions (pg_prepared_statement's among them),
//! the text search configurations and dictionaries, had none, so psql's
//! `\df+` and `\dF` showed an empty Description. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn built_ins_carry_postgresqls_descriptions() {
    let mut e = Engine::new();
    assert_eq!(
        run(
            &mut e,
            "SELECT obj_description(2510, 'pg_proc'), obj_description(13248, 'pg_ts_config'), \
             obj_description(3765, 'pg_ts_dict')"
        ),
        "get the prepared statements for this session|configuration for english language|\
         simple dictionary: just lower case and check for stopword"
    );
    // every function SPG lists in pg_catalog has one: the five PostgreSQL
    // leaves undescribed there (snowball's and plpgsql's handlers) SPG does
    // not list
    assert_eq!(
        run(
            &mut e,
            "SELECT count(*) FROM pg_proc WHERE pronamespace = 11 \
             AND obj_description(oid, 'pg_proc') IS NULL"
        ),
        "0"
    );
}
