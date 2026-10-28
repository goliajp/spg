//! 9.2.0 — `pg_get_viewdef` quotes every identifier PostgreSQL 18.6
//! quotes: a name with a `"` or a space, a mixed-case relation in the
//! FROM, and a column named by a keyword PostgreSQL reserves (`order`,
//! `end`, `user`). SPG wrote `FROM a"b.c` and `m.order AS end`, and a
//! stored body with such a column failed to parse back, so the view came
//! out on one line with `count_star()`. It quoted `begin`, `index` and
//! the other keywords PostgreSQL leaves bare.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn viewdef_quotes_the_identifiers_postgresql_quotes() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "create schema \"a\"\"b\"",
        "create table \"a\"\"b\".c (x int, \"Y\" int, \"select\" int, \"a b\" text)",
        "create view \"a\"\"b\".v as select x, \"Y\", \"select\", \"a b\" as \"Z z\" \
         from \"a\"\"b\".c where \"Y\" > 0",
        "create table \"Mixed\" (\"Col\" int, \"order\" int)",
        "create view \"V1\" as select m.\"Col\", m.\"order\" as \"end\", count(*) as \"Count\" \
         from \"Mixed\" m group by m.\"Col\", m.\"order\" order by \"Col\"",
        "create view v2 as select \"Col\" + 1 as \"plus one\", 'x'::text as \"user\" \
         from \"Mixed\" where \"order\" in (1, 2)",
        "create schema \"UP\"",
        "create table \"UP\".\"T t\" (\"from\" int)",
        "create view \"UP\".\"W\" as select t.\"from\" from \"UP\".\"T t\" t \
         join \"Mixed\" on \"Mixed\".\"Col\" = t.\"from\"",
        "create table uk (begin int, commit int, index int, \"to\" int, \"default\" int)",
        "create view ukv as select begin, commit, index, \"to\", \"default\" from uk",
        "create view v4 as select \"M m\".\"Col\" from \"Mixed\" \"M m\" \
         join \"Mixed\" \"end\" on \"end\".\"order\" = \"M m\".\"Col\"",
    ] {
        ok(&mut s, sql);
    }
    for (view, want) in [
        (
            "\"a\"\"b\".v",
            " SELECT x,\n    \"Y\",\n    \"select\",\n    \"a b\" AS \"Z z\"\n   \
             FROM \"a\"\"b\".c\n  WHERE (\"Y\" > 0);",
        ),
        (
            "\"V1\"",
            " SELECT \"Col\",\n    \"order\" AS \"end\",\n    count(*) AS \"Count\"\n   \
             FROM \"Mixed\" m\n  GROUP BY \"Col\", \"order\"\n  ORDER BY \"Col\";",
        ),
        (
            "v2",
            " SELECT (\"Col\" + 1) AS \"plus one\",\n    'x'::text AS \"user\"\n   \
             FROM \"Mixed\"\n  WHERE (\"order\" = ANY (ARRAY[1, 2]));",
        ),
        (
            "\"UP\".\"W\"",
            " SELECT t.\"from\"\n   FROM (\"UP\".\"T t\" t\n     \
             JOIN \"Mixed\" ON ((\"Mixed\".\"Col\" = t.\"from\")));",
        ),
        (
            "v4",
            " SELECT \"M m\".\"Col\"\n   FROM (\"Mixed\" \"M m\"\n     \
             JOIN \"Mixed\" \"end\" ON ((\"end\".\"order\" = \"M m\".\"Col\")));",
        ),
        (
            "ukv",
            " SELECT begin,\n    commit,\n    index,\n    \"to\",\n    \"default\"\n   FROM uk;",
        ),
    ] {
        let sql = format!(
            "select pg_get_viewdef('{}'::regclass)",
            view.replace('\'', "''")
        );
        assert_eq!(ok(&mut s, &sql), vec![want.to_string()], "{view}");
    }
    // pg_dump's path: off the search path, a public relation keeps `public`
    ok(&mut s, "set search_path = ''");
    assert_eq!(
        ok(&mut s, "select pg_get_viewdef('public.\"V1\"'::regclass)"),
        vec![
            " SELECT \"Col\",\n    \"order\" AS \"end\",\n    count(*) AS \"Count\"\n   \
             FROM public.\"Mixed\" m\n  GROUP BY \"Col\", \"order\"\n  ORDER BY \"Col\";"
                .to_string()
        ]
    );
}
