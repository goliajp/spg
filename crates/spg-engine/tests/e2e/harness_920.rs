//! The 9.2.0 engine cases' runner: each statement on one engine, its
//! output compared with PostgreSQL 18.6's as psql prints it unaligned;
//! where that was captured without the SQLSTATE, the code is left out of
//! the comparison.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn run(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| {
                r.values
                    .iter()
                    .map(|v| match v {
                        Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
                        Value::Null => String::new(),
                        other => spg_engine::eval::value_to_text(other),
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join("\n"),
        // the count a command tag ends in
        Ok(QueryResult::CommandOk { affected, .. }) => format!("#{affected}"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            // the server peels SPG's layer prefixes, `unsupported: ` off all but 42000
            let layers = ["parse: ", "storage: ", "eval: ", "corrupt on-disk format: "];
            let unsupported = (code != "42000").then_some("unsupported: ");
            let mut msg = msg.as_str();
            while let Some(l) = layers
                .iter()
                .copied()
                .chain(unsupported)
                .find(|l| msg.starts_with(l))
            {
                msg = &msg[l.len()..];
            }
            // the wire sends DETAIL, the table and the named fields apart
            let msg = spg_engine::error_fields::take_named(msg).0;
            let (main, detail) = msg.split_once(" DETAIL: ").unwrap_or((msg, ""));
            let main = spg_engine::sqlstate::without_table_suffix(&code, main);
            let detail = (!detail.is_empty()).then(|| format!("\nDETAIL:  {detail}"));
            format!("ERROR:  {code}: {main}{}", detail.unwrap_or_default())
        }
    }
}

pub(crate) fn check(cases: &[(&str, &str)]) {
    let mut e = Engine::new();
    for (sql, want) in cases {
        let got = run(&mut e, sql);
        let is_tag = |t: &str| {
            t.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == ' ')
        };
        if want.starts_with(|c: char| c.is_ascii_uppercase()) && is_tag(want) {
            assert!(!got.starts_with("ERROR"), "{sql}: {got}");
            let count = want.rsplit(' ').next().filter(|n| n.parse::<u64>().is_ok());
            if let (Some(n), Some(affected)) = (count, got.strip_prefix('#')) {
                assert_eq!(affected, n, "{sql}");
            }
            continue;
        }
        // psql prints a RETURNING's command tag after its rows
        let want = match want.rsplit_once('\n') {
            Some((rows, tag)) if is_tag(tag) && !got.ends_with(tag) => rows,
            _ => want,
        };
        let coded = want.as_bytes().get(13) == Some(&b':');
        let got = match got.strip_prefix("ERROR:  ") {
            Some(rest) if !coded => format!("ERROR:  {}", rest.get(7..).unwrap_or(rest)),
            _ => got,
        };
        assert_eq!(got, want, "{sql}");
    }
}
