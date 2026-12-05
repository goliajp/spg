//! 9.2.0 — under `C`, `POSIX` and `ucs_basic` PostgreSQL 18.6 folds the
//! case of ASCII letters alone wherever a regular expression is told to
//! ignore case: the `i` flag of every `regexp_*` function, `(?i)` in a
//! pattern, and a backreference. SPG folded every letter there, so
//! `regexp_replace('éÉ' collate "C", 'é', 'x', 'gi')` was `xx` where
//! PostgreSQL answers `xÉ`. Expected values are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_copy_903::rows;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn regex_case_folding_under_c_changes_ascii_letters_alone() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = common::ChildGuard(child);
    for sql in [
        "create table tr (a text collate \"C\", b text collate \"en_US\")",
        "insert into tr values ('Éa', 'Éa'), ('éA', 'éA')",
    ] {
        rows(&mut s, sql);
    }
    for (sql, want) in [
        (
            "select regexp_replace('éÉ' collate \"C\", 'é', 'x', 'gi'), \
             regexp_match('ÉB' collate \"C\", 'éb', 'i'), \
             regexp_count('éÉ' collate \"C\", 'é', 1, 'i')",
            "xÉ||1",
        ),
        (
            "select regexp_replace('éÉaA' collate \"C\", '[éa]', 'x', 'gi'), \
             regexp_replace('éÉaA' collate ucs_basic, 'é', 'x', 'gi'), \
             regexp_replace('éÉaA' collate \"POSIX\", 'A', 'x', 'gi')",
            "xÉxx|xÉaA|éÉxx",
        ),
        (
            "select array(select regexp_matches('éÉaA' collate \"C\", '[éa]', 'gi'))",
            "{{é},{a},{A}}",
        ),
        (
            "select regexp_matches('éÉaA' collate \"C\", '(é|a)', 'gi')",
            "{é}\n{a}\n{A}",
        ),
        (
            "select regexp_instr('Éé' collate \"C\", 'é', 1, 1, 0, 'i'), \
             regexp_substr('Éé' collate \"C\", 'é', 1, 1, 'i'), \
             regexp_like('É' collate \"C\", 'é', 'i'), regexp_like('A' collate \"C\", 'a', 'i')",
            "2|é|f|t",
        ),
        (
            "select regexp_split_to_array('aÉbéc' collate \"C\", 'é', 'i'), \
             regexp_split_to_array('aAbac' collate \"C\", 'a', 'i')",
            "{aÉb,c}|{\"\",\"\",b,c}",
        ),
        (
            "select regexp_split_to_table('aÉbéc' collate \"C\", 'é', 'i')",
            "aÉb\nc",
        ),
        (
            "select substring('xÉy' collate \"C\" from '(?i)é'), \
             substring('xÉy' collate \"en_US\" from '(?i)é'), \
             substring('xAy' collate \"C\" from '(?i)a')",
            "|É|A",
        ),
        (
            "select 'É' collate \"C\" ~ '(?i)é', 'É' collate \"en_US\" ~ '(?i)é', \
             'É' collate \"C\" ~ '(?c)é', 'É' collate \"C\" ~* '(?c)é'",
            "f|t|f|f",
        ),
        // a backreference compares the two texts by the same folding
        (
            "select regexp_like('éÉ' collate \"C\", '^(é)\\1$', 'i'), \
             regexp_like('éé' collate \"C\", '^(é)\\1$', 'i'), \
             regexp_like('aA' collate \"C\", '^(a)\\1$', 'i'), \
             regexp_like('éÉ' collate \"en_US\", '^(é)\\1$', 'i')",
            "f|t|t|t",
        ),
        (
            "select 'éÉ' collate \"C\" ~* '^(é)\\1$', 'aA' collate \"C\" ~* '^(a)\\1$', \
             'éÉ' collate \"en_US\" ~* '^(é)\\1$'",
            "f|t|t",
        ),
        (
            "select regexp_replace('ÉéÉ' collate \"C\", '[à-ê]', 'x', 'gi'), \
             regexp_replace('ÉéÉ' collate \"en_US\", '[à-ê]', 'x', 'gi')",
            "ÉxÉ|xxx",
        ),
        // a column's collation, in the projection and in compiled filters
        (
            "select string_agg(regexp_replace(a, 'é', 'x', 'gi') || ':' \
             || regexp_count(a, 'éa', 1, 'i') || ':' || regexp_replace(b, 'é', 'x', 'gi'), \
             ',' order by a) from tr",
            "Éa:0:xa,xA:1:xA",
        ),
        (
            "select count(*) from tr where regexp_like(a, 'éa', 'i')",
            "1",
        ),
        (
            "select count(*) from tr where regexp_like(b, 'éa', 'i')",
            "2",
        ),
        ("select count(*) from tr where a ~ '(?i)éa'", "1"),
        ("select count(*) from tr where a ~* 'éa'", "1"),
        (
            "select count(*) from tr where regexp_count(a, 'é', 1, 'i') > 0",
            "1",
        ),
        (
            "select string_agg(r, ',' order by r) from \
             (select regexp_replace(a, 'é', 'x', 'gi') r from tr group by 1) g",
            "xA,Éa",
        ),
    ] {
        let mut got = rows(&mut s, sql);
        got.truncate(got.trim_end_matches('\n').len());
        assert_eq!(got, want, "{sql}");
    }
}
