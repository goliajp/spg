use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn ints() -> Engine {
    let mut e = Engine::new();
    assert_eq!(run(&mut e, "CREATE TABLE vals (a int)"), "");
    assert_eq!(run(&mut e, "INSERT INTO vals VALUES (1)"), "");
    e
}

#[test]
fn nullif_reads_unknown_string_as_the_equality_operands_type() {
    let mut e = ints();
    assert_eq!(
        run(
            &mut e,
            "SELECT nullif(a,'1'), nullif('1',a), nullif(a,'2'), pg_typeof(nullif('2',a)) FROM vals"
        ),
        "||1|integer"
    );
    assert_eq!(
        run(&mut e, "SELECT a FROM vals WHERE nullif(a,'1') IS NULL"),
        "1"
    );
    assert_eq!(
        run(&mut e, "SELECT nullif(a,'x') FROM vals WHERE false"),
        "ERROR:  22P02: invalid input syntax for type integer: \"x\""
    );
}

#[test]
fn unary_plus_reads_an_unknown_literal_as_double_precision() {
    let mut e = Engine::new();
    assert_eq!(
        run(&mut e, "SELECT +'x'"),
        "ERROR:  22P02: invalid input syntax for type double precision: \"x\""
    );
    assert_eq!(
        run(
            &mut e,
            "SELECT +'3.5', pg_typeof(+'3.5'), +NULL, pg_typeof(+NULL)"
        ),
        "3.5|double precision||double precision"
    );
}
