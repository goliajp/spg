//! 9.2.0 — the english dictionary stems as PostgreSQL 18.6's does, with
//! Snowball's English (Porter2) algorithm: `quickly` is `quick`, so a
//! document saying `quickly` matches a query for `quick`. SPG ran the
//! original Porter algorithm, stemmed `quickly` to `quickli`, and such a
//! query returned no row without an error. A word over 1000 bytes is
//! kept whole by every Snowball dictionary.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn english_stems_as_pg_does() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        (
            "SELECT string_agg(w || '=' || array_to_string(ts_lexize('english_stem', w), ','), ' ' ORDER BY o) \
             FROM unnest(ARRAY['quickly','generously','happily','skies','dying','news','proceed','exceed',\
             'gently','early','only','innings','communism','universe','generate','ies','sky','cried','ties',\
             'added','evening','emergency','internally','organization','paste','anthropologist','hying']) \
             WITH ORDINALITY AS t(w, o)",
            "quickly=quick generously=generous happily=happili skies=sky dying=die news=news \
             proceed=proceed exceed=exceed gently=gentl early=earli only= innings=inning \
             communism=communism universe=univers generate=generat ies=ie sky=sky cried=cri ties=tie \
             added=add evening=even emergency=emerg internally=intern organization=organ paste=past \
             anthropologist=anthropologist hying=hy",
        ),
        (
            "SELECT to_tsvector('english', 'he ran quickly') @@ to_tsquery('english', 'quick'), \
             to_tsvector('english', 'a quick fox') @@ to_tsquery('english', 'quickly'), \
             to_tsvector('english', 'generously given') @@ to_tsquery('english', 'generous'), \
             'quick:1'::tsvector @@ to_tsquery('english', 'quickly')",
            "t|t|t|t",
        ),
        (
            "SELECT to_tsvector('english', 'quickly happily running relational conditional generously')",
            "'condit':5 'generous':6 'happili':2 'quick':1 'relat':4 'run':3",
        ),
        (
            "SELECT right(array_to_string(ts_lexize('english_stem', repeat('a', 997) || 'ing'), ','), 4), \
             right(array_to_string(ts_lexize('english_stem', repeat('a', 998) || 'ing'), ','), 4), \
             right(array_to_string(ts_lexize('french_stem', repeat('a', 996) || 'ement'), ','), 5)",
            "aaaa|aing|ement",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
