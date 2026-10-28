//! 9.2.0 — the catalog's definitions quote every name PostgreSQL 18.6
//! quotes, so pg_dump's output restores: an index's, a constraint's, a
//! serial column's default and a function's arguments. SPG wrote
//! `CREATE INDEX Idx One ON public.Mixed USING btree (order, …)`,
//! `FOREIGN KEY (end) REFERENCES Mixed(order)` and
//! `nextval('Mixed_a b_seq'::regclass)`, cut an index in a schema named
//! `a"b` off at its name, and wrote a parameter named `in` bare, which
//! PostgreSQL reads back as the IN mode with no name.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn catalog_definitions_quote_the_names_postgresql_quotes() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "create schema \"a\"\"b\"",
        "create table \"Mixed\" (\"Col\" int primary key, \"order\" int unique, \"user\" text, \
         \"a b\" serial, \"end\" int, constraint \"Check Me\" check (\"end\" > 0))",
        "create table \"a\"\"b\".\"Kid\" (id int, \"Ref\" int references \"Mixed\" (\"Col\"), \
         \"end\" int references \"Mixed\" (\"order\") on delete cascade)",
        "create index \"Idx One\" on \"Mixed\" (\"order\", lower(\"user\"))",
        "create unique index on \"a\"\"b\".\"Kid\" (\"Ref\") where \"end\" is not null",
        "create function \"a\"\"b\".\"Fn\"(\"in\" int, \"Big\" text, out \"end\" int) \
         language sql as 'select $1 + 1'",
        "create procedure \"a\"\"b\".\"Pr\"(\"in\" int) language sql as 'select 1'",
        "create table \"P p\" (\"K\" int, \"end\" int) partition by range (\"K\")",
        "create index \"Pi\" on \"P p\" (\"K\", \"end\")",
    ] {
        ok(&mut s, sql);
    }
    let indexes = "select pg_get_indexdef(indexrelid) from pg_index \
                   where indrelid in ('\"Mixed\"'::regclass, '\"a\"\"b\".\"Kid\"'::regclass) \
";
    let mut got = ok(&mut s, indexes);
    got.sort();
    assert_eq!(
        got,
        vec![
            "CREATE INDEX \"Idx One\" ON public.\"Mixed\" USING btree (\"order\", lower(\"user\"))",
            "CREATE UNIQUE INDEX \"Kid_Ref_idx\" ON \"a\"\"b\".\"Kid\" USING btree (\"Ref\") \
             WHERE (\"end\" IS NOT NULL)",
            "CREATE UNIQUE INDEX \"Mixed_order_key\" ON public.\"Mixed\" USING btree (\"order\")",
            "CREATE UNIQUE INDEX \"Mixed_pkey\" ON public.\"Mixed\" USING btree (\"Col\")",
        ]
    );
    assert_eq!(
        ok(
            &mut s,
            "select pg_get_indexdef('\"Mixed_order_key\"'::regclass, 1, false)"
        ),
        vec!["\"order\""]
    );
    let sorted = |mut rows: Vec<String>| {
        rows.sort();
        rows
    };
    // a partitioned parent's index, which has no storage of its own
    assert_eq!(
        ok(&mut s, "select pg_get_indexdef('\"Pi\"'::regclass)"),
        vec!["CREATE INDEX \"Pi\" ON ONLY public.\"P p\" USING btree (\"K\", \"end\")"]
    );
    assert_eq!(
        ok(
            &mut s,
            "select pg_get_indexdef('\"Pi\"'::regclass, 2, false)"
        ),
        vec!["\"end\""]
    );
    let constraints = |rel: &str| {
        format!(
            "select conname || ': ' || pg_get_constraintdef(oid) from pg_constraint \
             where conrelid = '{rel}'::regclass"
        )
    };
    assert_eq!(
        sorted(ok(&mut s, &constraints("\"Mixed\""))),
        vec![
            "Check Me: CHECK ((\"end\" > 0))",
            "Mixed_Col_not_null: NOT NULL \"Col\"",
            "Mixed_a b_not_null: NOT NULL \"a b\"",
            "Mixed_order_key: UNIQUE (\"order\")",
            "Mixed_pkey: PRIMARY KEY (\"Col\")",
        ]
    );
    let defaults = "select pg_get_expr(adbin, adrelid) from pg_attrdef \
                    where adrelid = 'public.\"Mixed\"'::regclass";
    let functions = "select pg_get_function_arguments(oid) || ' | ' || \
                     pg_get_function_identity_arguments(oid) from pg_proc where proname = 'Fn'";
    for (sql, want) in [
        (
            constraints("\"a\"\"b\".\"Kid\""),
            vec![
                "Kid_Ref_fkey: FOREIGN KEY (\"Ref\") REFERENCES \"Mixed\"(\"Col\")",
                "Kid_end_fkey: FOREIGN KEY (\"end\") REFERENCES \"Mixed\"(\"order\") ON DELETE CASCADE",
            ],
        ),
        (
            defaults.to_string(),
            vec!["nextval('\"Mixed_a b_seq\"'::regclass)"],
        ),
        (
            functions.to_string(),
            vec![
                "\"in\" integer, \"Big\" text, OUT \"end\" integer | \
             \"in\" integer, \"Big\" text, OUT \"end\" integer",
            ],
        ),
        (
            "select pg_get_functiondef(oid) from pg_proc where proname = 'Fn'".to_string(),
            vec![
                "CREATE OR REPLACE FUNCTION \"a\"\"b\".\"Fn\"(\"in\" integer, \"Big\" text, \
                 OUT \"end\" integer)\n RETURNS integer\n LANGUAGE sql\n\
                 AS $function$select $1 + 1$function$\n",
            ],
        ),
        (
            "select pg_get_functiondef(oid) from pg_proc where proname = 'Pr'".to_string(),
            vec![
                "CREATE OR REPLACE PROCEDURE \"a\"\"b\".\"Pr\"(IN \"in\" integer)\n \
                 LANGUAGE sql\nAS $procedure$select 1$procedure$\n",
            ],
        ),
    ] {
        assert_eq!(sorted(ok(&mut s, &sql)), want, "{sql}");
    }
    // pg_dump's path: off the search path, public's relations keep `public`
    ok(&mut s, "set search_path = ''");
    assert_eq!(
        ok(&mut s, defaults),
        vec!["nextval('public.\"Mixed_a b_seq\"'::regclass)"]
    );
    assert_eq!(
        sorted(ok(&mut s, &constraints("\"a\"\"b\".\"Kid\""))),
        vec![
            "Kid_Ref_fkey: FOREIGN KEY (\"Ref\") REFERENCES public.\"Mixed\"(\"Col\")",
            "Kid_end_fkey: FOREIGN KEY (\"end\") REFERENCES public.\"Mixed\"(\"order\") \
             ON DELETE CASCADE",
        ]
    );
}
