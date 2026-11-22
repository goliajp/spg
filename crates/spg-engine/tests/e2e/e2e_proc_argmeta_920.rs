//! 9.2.0 — a built-in's argument metadata in pg_proc: provariadic,
//! pronargdefaults, proallargtypes, proargmodes, proargnames and
//! proargdefaults were 0 or NULL for every built-in. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn built_ins_carry_their_argument_metadata() {
    let mut e = Engine::new();
    assert_eq!(
        run(
            &mut e,
            "SELECT proname, provariadic, pronargdefaults, proallargtypes, proargmodes, \
             proargnames, pg_get_expr(proargdefaults, 0) FROM pg_proc \
             WHERE oid IN (438, 2510, 4006) ORDER BY oid"
        ),
        "num_nulls|2276|0|{2276}|{v}||\n\
         pg_prepared_statement|0|0|{25,25,1184,2211,2211,16,20,20}|{o,o,o,o,o,o,o,o}|\
         {name,statement,prepare_time,parameter_types,result_types,from_sql,generic_plans,custom_plans}|\n\
         jsonb_path_query|0|2|||{target,path,vars,silent}|'{}'::jsonb, false"
    );
}
