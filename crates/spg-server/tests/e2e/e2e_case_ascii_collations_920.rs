//! 9.2.0 — under `C`, `POSIX`, `ucs_basic` and a builtin or libc
//! collation whose character class is `C`, PostgreSQL 18.6 changes the case
//! of ASCII letters alone: in `upper`, `lower`, `initcap` and `casefold`, in
//! `ILIKE` and in `~*`. SPG changed every letter, so `upper('é' collate "C")`
//! was `É` and `'é' ilike 'É' collate "C"` was true. Expected values are
//! PostgreSQL 18.6's.

use crate::common;
use crate::e2e_collations_920::start_locale;
use crate::e2e_copy_903::rows;
use crate::e2e_table_locks_920::{connect, unique_dir};

#[test]
fn ascii_collations_change_the_case_of_ascii_letters_alone() {
    let dir = unique_dir();
    // measured in an en_US.utf8 database, where an uncollated value maps
    // every letter; one created under C maps ASCII letters alone
    let (child, addr) = start_locale(&dir);
    let mut s = connect(&addr);
    let _child = common::ChildGuard(child);
    for sql in [
        "create collation bc (provider = builtin, locale = 'C')",
        "create collation lc (provider = libc, locale = 'C')",
        "create collation lx (provider = libc, lc_collate = 'C', lc_ctype = 'en_US.utf8')",
        "create collation ly (provider = libc, lc_collate = 'en_US.utf8', lc_ctype = 'C')",
        "create table t (a text collate \"C\", b text collate ucs_basic, c text, d name)",
        "insert into t values ('éa bÉ','éa bÉ','éa bÉ','éa bÉ'), ('Éa','Éa','Éa','Éa'), \
         ('ea','ea','ea','ea')",
    ] {
        rows(&mut s, sql);
    }
    for (sql, want) in [
        (
            "select upper('é' collate \"C\"), lower('É' collate ucs_basic), \
             initcap('éa bÉ' collate \"C\"), 'é' ilike 'É' collate \"C\", \
             'é' ~* 'É' collate ucs_basic",
            "é|É|éA BÉ|f|f",
        ),
        (
            "select upper('éa İi bÉ' collate bc), upper('éa İi bÉ' collate lc), \
             upper('éa İi bÉ' collate lx), upper('éa İi bÉ' collate ly)",
            "éA İI BÉ|éA İI BÉ|ÉA İI BÉ|éA İI BÉ",
        ),
        (
            "select initcap('éa İi bÉ 3x x3Ä' collate \"POSIX\"), \
             initcap('éa İi bÉ' collate lx), lower('ÉA İI' collate ly)",
            "éA İI BÉ 3x X3Ä|Éa İi Bé|Éa İi",
        ),
        (
            "select casefold('ÉA ẞ ß' collate \"C\"), casefold('ÉA ẞ ß' collate ucs_basic), \
             casefold('ÉA' collate pg_c_utf8)",
            "Éa ẞ ß|Éa ẞ ß|éa",
        ),
        (
            "select 'É' ilike 'é' collate lc, 'É' ilike 'é' collate lx, 'É' ~* 'é' collate ly, \
             'Éa' ilike 'éA' collate \"POSIX\", 'Ea' ilike 'eA' collate \"C\", \
             'Ea' ~* 'eA' collate \"C\"",
            "f|t|f|f|t|t",
        ),
        (
            "select 'é' collate \"C\" ~* 'É', 'é' ~* 'É' collate \"en_US\", \
             'é' collate \"C\" ilike 'É', regexp_like('aÉ' collate \"C\", 'Aé', 'i'), \
             regexp_like('aé' collate \"C\", 'Aé', 'i'), regexp_like('aÉ' collate \"C\", 'Aé', 'c')",
            "f|t|f|f|t|f",
        ),
        (
            "select 'x' ~* '[À-Ä]' collate \"C\", 'â' ~* '[À-Ä]' collate \"C\", \
             'B' ~* '[a-c]' collate \"C\", 'b' ~* '[^A-C]' collate \"C\"",
            "f|f|t|f",
        ),
        (
            "select upper(a), upper(b), upper(c), lower(a), initcap(b), upper(d), \
             a ilike 'ÉA%', b ~* '^ÉA', c ilike 'ÉA%', d ~* '^ÉA' from t where c = 'éa bÉ'",
            "éA BÉ|éA BÉ|ÉA BÉ|éa bÉ|éA BÉ|éA BÉ|f|f|t|f",
        ),
        // the compiled filters, beside the interpreted calls above
        ("select count(*) from t where a ilike 'éa%'", "1"),
        ("select count(*) from t where b ~* '^éa'", "1"),
        ("select count(*) from t where c ilike 'éa%'", "2"),
        ("select count(*) from t where c ~* '^éa'", "2"),
        ("select count(*) from t where a ilike 'EA%'", "1"),
        ("select count(*) from t where a !~* '^EA'", "2"),
        (
            "select count(*) from t where c collate \"C\" ilike 'éa%'",
            "1",
        ),
        ("select count(*) from t where upper(a) = 'éA BÉ'", "1"),
        ("select count(*) from t where lower(b) = 'éa bÉ'", "1"),
        ("select count(*) from t where upper(c) = 'ÉA BÉ'", "1"),
        (
            "select count(*) from t where upper(c collate \"C\") = 'éA BÉ'",
            "1",
        ),
        (
            "select string_agg(upper(a), ',' order by a) from t",
            "EA,ÉA,éA BÉ",
        ),
        (
            "select string_agg(lower(b) || initcap(d), ',' order by a) from t",
            "eaEa,ÉaÉA,éa bÉéA BÉ",
        ),
    ] {
        let mut got = rows(&mut s, sql);
        got.truncate(got.trim_end_matches('\n').len());
        assert_eq!(got, want, "{sql}");
    }
}
