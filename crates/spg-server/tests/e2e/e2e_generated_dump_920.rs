//! 9.2.0 — a generated column's expression is in `pg_attrdef`, so
//! `pg_dump` writes `GENERATED ALWAYS AS (…) STORED`.
//!
//! `pg_attrdef` had no row for it and `atthasdef` said false, so a dump
//! wrote the column as a plain one and the restored table computed
//! nothing. Expected values are PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_generated_columns_expression_is_where_pg_dump_reads_it() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE TABLE gt (v int DEFAULT 1, g int GENERATED ALWAYS AS (v * 2) STORED)",
    );
    let check = |s: &mut std::net::TcpStream| {
        assert_eq!(
            ok(
                s,
                "SELECT attname, atthasdef, attgenerated FROM pg_attribute \
                 WHERE attrelid = 'gt'::regclass AND attnum > 0 ORDER BY attnum"
            ),
            ["v|t|", "g|t|s"]
        );
        assert_eq!(
            ok(
                s,
                "SELECT a.attname, pg_get_expr(d.adbin, d.adrelid) FROM pg_attrdef d \
                 JOIN pg_attribute a ON a.attrelid = d.adrelid AND a.attnum = d.adnum \
                 WHERE d.adrelid = 'gt'::regclass ORDER BY 1"
            ),
            ["g|(v * 2)", "v|1"]
        );
        assert_eq!(
            ok(
                s,
                "SELECT column_name, column_default, is_generated, generation_expression \
                 FROM information_schema.columns WHERE table_name = 'gt' ORDER BY ordinal_position"
            ),
            ["v|1|NEVER|NULL", "g|NULL|ALWAYS|(v * 2)"]
        );
    };
    let mut child = across_restarts(&dir, child, check);
    child.kill().unwrap();
    child.wait().unwrap();
}
