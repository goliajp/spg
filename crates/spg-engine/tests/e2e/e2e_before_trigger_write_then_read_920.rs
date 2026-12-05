use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn e2e_before_trigger_write_then_read_920() {
    let mut engine = Engine::new();
    for sql in [
        "CREATE TABLE acct (id int PRIMARY KEY, bal int)",
        "CREATE TABLE mv (acct int, amt int)",
        "INSERT INTO acct VALUES (1, 100)",
        "CREATE FUNCTION debit() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
            UPDATE acct SET bal = bal - NEW.amt WHERE id = NEW.acct;
            IF (SELECT bal FROM acct WHERE id = NEW.acct) < 0 THEN
                RAISE EXCEPTION 'insufficient funds';
            END IF;
            RETURN NEW;
         END $$",
        "CREATE TRIGGER debit BEFORE INSERT ON mv FOR EACH ROW EXECUTE FUNCTION debit()",
    ] {
        engine.execute(sql).unwrap();
    }
    let result = run(&mut engine, "INSERT INTO mv VALUES (1,60), (1,60)");
    assert_eq!(result, "ERROR:  P0001: insufficient funds");
    assert_eq!(run(&mut engine, "SELECT bal FROM acct"), "100");
    assert_eq!(run(&mut engine, "SELECT count(*) FROM mv"), "0");

    for sql in [
        "CREATE TABLE tq (id int, n int, prior int)",
        "CREATE TABLE tq_log (id int)",
        "CREATE FUNCTION log_insert() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
            INSERT INTO tq_log VALUES (NEW.id);
            NEW.n := (SELECT count(*) FROM tq_log);
            NEW.prior := (SELECT count(*) FROM tq);
            RETURN NEW;
         END $$",
        "CREATE TRIGGER log_insert BEFORE INSERT ON tq FOR EACH ROW EXECUTE FUNCTION log_insert()",
        "INSERT INTO tq (id) VALUES (10), (20), (30)",
    ] {
        engine.execute(sql).unwrap();
    }
    assert_eq!(
        run(&mut engine, "SELECT * FROM tq ORDER BY id"),
        "10|1|0\n20|2|1\n30|3|2"
    );
    assert_eq!(run(&mut engine, "SELECT count(*) FROM tq_log"), "3");
}
