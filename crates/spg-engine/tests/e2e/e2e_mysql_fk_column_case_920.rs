//! 9.2.0 — a MySQL foreign key names its columns without regard to case,
//! as MySQL 9.7 does: `FOREIGN KEY (PID) REFERENCES pa (ID)` finds the
//! columns declared `Pid` and `Id`, in CREATE TABLE and ALTER TABLE alike.
//! SPG refused it with 1054, column "pid" does not exist.

use spg_engine::Engine;

#[test]
fn a_foreign_key_finds_its_columns_without_case() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create table pa (Id int primary key, Code varchar(5) unique)",
        "create table c1 (Pid int, foreign key (Pid) references pa (Id))",
        "create table c2 (pid int, foreign key (PID) references pa (ID))",
        "create table c3 (Pc varchar(5), foreign key (pc) references pa (code))",
        "create table c4 (Pid int)",
        "alter table c4 add foreign key (PID) references pa (iD)",
        "insert into pa values (1, 'a')",
        "insert into c1 values (1)",
        "insert into c2 values (1)",
        "insert into c3 values ('a')",
        "insert into c4 values (1)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    for sql in [
        "insert into c1 values (2)",
        "insert into c2 values (2)",
        "insert into c3 values ('b')",
        "insert into c4 values (3)",
    ] {
        let err = e.execute(sql).unwrap_err().to_string();
        assert!(err.contains("foreign key"), "{sql}: {err}");
    }
}
