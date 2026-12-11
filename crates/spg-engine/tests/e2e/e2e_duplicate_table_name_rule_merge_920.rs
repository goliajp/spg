//! 9.2.0 — a rule action's top-level FROM shares one level with the
//! rule's `new` and `old`, whatever the event, and PostgreSQL 18.6
//! refuses a name given twice there (42712): a SELECT's FROM, an
//! INSERT … SELECT's, an UPDATE's FROM and a DELETE's USING, while a
//! subquery, a set operation's branch, a WITH query and the WHERE are
//! levels of their own.

use spg_engine::Engine;

use crate::e2e_duplicate_table_name_920::{answer, run_cases};

const DUP_NEW: &str = "ERROR: 42712: table name \"new\" specified more than once";
const DUP_OLD: &str = "ERROR: 42712: table name \"old\" specified more than once";

/// Each rule and PostgreSQL 18.6's answer.
const RULES: &str = r#"
create table t (a int)
create table u (a int)
create rule r0 as on insert to t do also select 1 from t new	DUP_NEW
create rule r0b as on insert to t do also select 1 from u old	DUP_OLD
create rule r1 as on update to t do also select 1 from t old	DUP_OLD
create rule r1b as on update to t do also select 1 from u new	DUP_NEW
create rule r2 as on delete to t do also select 1 from t new	DUP_NEW
create rule r3 as on delete to t do also select 1 from t old	DUP_OLD
create rule r4 as on insert to t do also select 1 from t as x, t as new	DUP_NEW
create rule r5 as on insert to t do also insert into t select 1 from t new	DUP_NEW
create rule r6 as on insert to t do also select 1 from (select 1 from t new) s
create rule r7 as on insert to t do also select (select 1 from t new)
create rule r8 as on insert to t do also select 1 from u join t new on true	DUP_NEW
create rule r9 as on insert to t do also update u set a = 1 from t new	DUP_NEW
create rule r10 as on insert to t do also delete from u using t old	DUP_OLD
create rule r11 as on insert to t do also update u new set a = 1
create rule r12 as on insert to t do also delete from u old
create rule r13 as on insert to t do also select 1 from t "NEW"
create rule r14 as on insert to t do also select 1 from t "new"	DUP_NEW
create rule r15 as on insert to t do also insert into u values ((select 1 from t new))
create rule r16 as on insert to t do also with c as (select 1 from t new) select 1
create rule r17 as on insert to t do also select 1 from u, lateral (select 1 from t new) s
create rule r18 as on insert to t do also select 1 from t new union select 1
create rule r19 as on insert to t do also select 1 union select 1 from t new
create rule r20 as on insert to t do also (select 1 from t new)	DUP_NEW
create rule r21 as on insert to t do also select 1 from t as new(z)	DUP_NEW
create rule r22 as on insert to t do also select 1 from generate_series(1,2) new	DUP_NEW
create rule r23 as on insert to t do also select 1 from (select 1) new	DUP_NEW
create rule r25 as on insert to t do also insert into u select 1 from t old	DUP_OLD
create rule r27 as on insert to t where exists (select 1 from t new) do also select 1
create rule r28 as on insert to t do also (select 1 from t new; select 2)	DUP_NEW
create rule r29 as on insert to t do also select 1 from t "New"
create rule r30 as on insert to t do also insert into u select 1 from t new union select 2
create rule r31 as on update to t do also update u new set a = 1 from t x
create rule r32 as on update to t do also delete from u using t new	DUP_NEW
"#;

fn rule_answer(e: &mut Engine, sql: &str) -> String {
    let got = answer(e, sql);
    got.replace(DUP_NEW, "DUP_NEW").replace(DUP_OLD, "DUP_OLD")
}

#[test]
fn a_rule_action_binding_new_or_old_again_is_refused() {
    run_cases(RULES, rule_answer);
}
