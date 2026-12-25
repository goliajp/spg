//! A log 9.1.0 wrote, of writes that name a view of `public` bare. 9.1.0 took
//! such a write through that view whatever the search path, also where the
//! path had a table of the name first; its log replays through the view too.
//!
//! Each fixture is the log the published 9.1.0 server left when killed before
//! any checkpoint, and each expected row what it read just before, but for
//! those a test says differ. The path is `s, public` in `-first`, `-nested`
//! and `-stack-first`, `public, s` in `-last`, and `s` in the `-only` ones.

mod owners;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::e2e_comments_920::copy_dir;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

type Reads = &'static [(&'static str, &'static str)];

fn fixture(name: &str) -> PathBuf {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join(
        "../../xtests/upgrade-fixtures/replay-resolution/910-wal-public-view-".to_owned() + name,
    );
    let dir = unique_dir();
    copy_dir(&from, &dir);
    dir
}

/// Each query's rows, or each table's in order, after the replay and after a
/// restart.
fn replays_to(name: &str, reads: &[Reads]) {
    let dir = fixture(name);
    for round in ["replayed", "restarted"] {
        let (mut child, mut s) = start(&dir);
        let mut wrong = Vec::new();
        for (read, want) in reads.iter().copied().flatten() {
            let sql = if read.contains(' ') {
                (*read).to_owned()
            } else {
                format!("SELECT * FROM {read} ORDER BY 1, 2")
            };
            let got = ok(&mut s, &sql).join(" ");
            if got != *want {
                wrong.push(format!("{read}: {got:?}, 9.1.0 had {want:?}"));
            }
        }
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(wrong.is_empty(), "{round}:\n{}", wrong.join("\n"));
    }
}

/// The start on `dir` stops, naming `text`; what it said.
pub(crate) fn start_refuses(dir: &Path, text: &str) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_spg-server"))
        .arg("127.0.0.1:0")
        .arg(dir.join("d.spgdb"))
        .arg("-")
        .arg(dir.join("d.wal"))
        .env("SPG_PG_ADDR", "127.0.0.1:0")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("the server started where it should stop with {text:?}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let out = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success() && stderr.contains(text), "{stderr}");
    stderr
}

/// Every way to write, each through its own view over `<name>_b`.
const EVERY_VERB: Reads = &[
    ("s.ins", "1|s 2|s 3|s"),
    ("s.upd", "1|s 2|s 3|s"),
    ("public.del_b", "2|pub 3|pub"),
    ("s.del", "1|s 2|s 3|s"),
    ("s.mrg", "1|s 2|s 3|s"),
    ("public.cpy_b", "1|pub 2|pub 3|pub 41|copy 42|copy 43|copy"),
    ("s.cpy", "1|s 2|s 3|s"),
    ("s.ups", "1|s 2|s 3|s"),
    ("public.ret_b", "1|pub 2|r2 21|r"),
    ("s.ret", "1|s 2|s 3|s"),
    ("public.cte_b", "1|pub 2|pub 3|pub 31|c 32|c2"),
    ("s.cte", "1|s 2|s 3|s"),
    ("public.trn_b", "2|t2 3|pub 51|t 53|t"),
    ("s.trn", "1|s 2|s 3|s"),
    ("public.pdo_b", "1|d 3|pub 101|d 102|dx"),
    ("s.pdo", "1|s 2|s 3|s"),
    ("public.pfn_b", "1|pub 2|pub 3|pub"),
    ("s.pfn", "1|s 2|s 3|s"),
    ("public.qpub_b", "1|q 3|qm 61|q 62|qm"),
    ("s.qpub", "1|s 2|s 3|s"),
    ("public.qs_b", "1|pub 2|pub 3|pub"),
    ("s.qs", "1|q 3|qm 61|q 62|qm"),
    ("s.both_v", ""),
    ("public.filt_b", "1|pub 2|f"),
    ("s.filt", "1|s 2|s 3|s"),
    ("SELECT a, b FROM s.ren ORDER BY 1, 2", "1|s 2|s"),
    ("public.lay_b", ""),
    ("s.lay", "1|s"),
    ("s.lay1", "91|l 92|l"),
    ("public.src", "2|src 9|src"),
    ("s.src", "3|s.src 8|s.src"),
    ("public.ren_b", "5|n 101|pub"),
    ("SELECT count(*) FROM public.after_all", "1"),
    ("SELECT last_value, is_called FROM public.sq", "1|t"),
];

/// Where the source table `src` and the base `both_b` are those of `s`.
const S_FIRST: Reads = &[
    (
        "public.ins_b",
        "1|pub 2|pub 3|pub 11|w 12|w2 23|s.src 28|s.src 31|seq",
    ),
    ("public.upd_b", "1|w 2|pub 3|s.src"),
    ("public.mrg_b", "1|pub 2|m 8|s.src 12|m"),
    ("public.both_b", ""),
    ("s.both_b", "71|v2 73|v"),
];

const NO_KEY: Reads = &[("public.ups_b", "1|pub 2|pub 2|up 2|up2 3|pub")];
const KEYED: Reads = &[("public.ups_b", "1|pub 2|up2 3|pub")];

const PUBLIC_FIRST: Reads = &[
    (
        "public.ins_b",
        "1|pub 2|pub 3|pub 11|w 12|w2 22|src 29|src 31|seq",
    ),
    ("public.upd_b", "1|w 2|src 3|pub"),
    ("public.mrg_b", "1|pub 3|pub 9|src 12|m"),
    ("public.both_b", "71|v2 73|v"),
    ("s.both_b", ""),
];

/// INSTEAD OF triggers, triggers of the base, a rule, a check option, a view
/// that takes no write, and a cascade. The row of `lg` saying which SQLSTATE
/// that view refused with is left out: 9.1.0 had 42000, this release 55000.
const TRIGGERS: Reads = &[
    (
        "SELECT how, op, a FROM public.lg WHERE how <> 'grouped' ORDER BY 1, 2, 3",
        "base_t|DELETE|2 base_t|INSERT|11 base_t|UPDATE|1 check|44000|0 dup|23505|0 instead|DELETE|2 instead|INSERT|11 instead|UPDATE|1",
    ),
    ("public.ib", "1|pub 2|pub"),
    ("s.iv", "1|s 2|s"),
    ("public.tb", "1|t 11|t"),
    ("s.tv", "1|s 2|s"),
    ("public.rb", "11|r"),
    ("s.rv", "1|s 2|s"),
    ("public.cb", "11|c"),
    ("s.cv", ""),
    ("public.gb", ""),
    ("s.gv", ""),
    ("public.fb", "2|pub 3|f"),
    ("s.fv", "1|s 2|s"),
    ("SELECT id FROM public.fc ORDER BY 1", "2"),
    ("SELECT count(*) FROM public.after_all", "1"),
];

/// Trigger bodies, prepared statements, a WITH query and a temporary table of
/// the view's name, columns read by the view's name, defaults and serials.
/// Row 4 of `a_b` is left out: 9.1.0 did not log the EXPLAIN ANALYZE INSERT.
const NESTED: Reads = &[
    (
        "SELECT * FROM public.a_b WHERE a <> 4 ORDER BY 1, 2",
        "2|p2 5|cte",
    ),
    ("s.av", ""),
    ("public.t_b", "1|temp2"),
    ("s.tmpv", ""),
    ("public.w_b", "2|w!"),
    ("s.wv", "1|s"),
    ("public.d_b", "7|def|14 7|x|14 9|def|18"),
    ("s.dv", ""),
    ("public.srl_b", "1|one 2|two"),
    ("s.srl", ""),
    ("public.only_b", "1|only"),
    ("public.q_b", "1|quoted"),
    (r#"s."Qv""#, ""),
    ("public.lg", "moved|1"),
    ("SELECT * FROM public.ev ORDER BY 1", "1"),
    (
        "SELECT last_value, is_called FROM public.srl_b_id_seq",
        "2|t",
    ),
    ("SELECT last_value, is_called FROM s.srl_id_seq", "1|f"),
    ("SELECT count(*) FROM public.after_all", "1"),
];

/// Views over views, a body that wrote `public.w` where `s.w` is, statements
/// prepared before their view is made or dropped, and WITH bodies.
const STACK: Reads = &[
    ("public.k_b", "1|k2 2|km"),
    ("s.k", ""),
    ("public.q_b", "1|q"),
    ("s.q", ""),
    ("s.q_other", ""),
    ("public.sq_b", "1|sq"),
    ("s.sqv", ""),
    ("public.w", ""),
    ("s.w", "1|w"),
    ("s.wv", ""),
    ("public.pr_b", "1|prep"),
    ("s.pr", "2|prep"),
    ("public.late_b", "2|prep"),
    ("s.late", "1|prep"),
    ("public.cu_b", "1|pub 2|pub"),
    ("s.cu", "1|s 2|s"),
    ("public.pt", "5|p2"),
    ("s.ptv", ""),
    ("public.ic_b", "3|ic 4|ic 6|mc"),
    ("s.ic", ""),
    ("SELECT a FROM s.sink ORDER BY 1", "2"),
    ("SELECT count(*) FROM public.after_all", "1"),
];

/// A view over a view `<name>1`, where `s` has a table of that name. 9.1.0 put
/// the row 3 a MERGE inserted in `mg_b`; it goes where its matched rows are.
const STACK_TABLE: Reads = &[
    ("public.iv_b", "1|base 2|base"),
    ("s.iv1", "1|s 2|s 3|v 4|r"),
    ("public.is__b", "1|base 2|base 7|src"),
    ("s.is_1", "1|s 2|s"),
    ("public.ic_b", "1|base 2|base 8|c"),
    ("s.ic1", "1|s 2|s 9|c9 10|c10"),
    ("public.id_b", "1|base 2|base"),
    ("s.id1", "1|s 2|s 88|NULL"),
    ("public.im_b", "1|base 2|base"),
    ("s.im1", "1|s 2|s 5|NULL 6|NULL"),
    ("public.ir_b", "1|base 2|base"),
    ("s.ir1", "1|s 2|s 3|k"),
    ("public.co_b", "1|base 2|base"),
    ("s.co1", "1|s 2|s"),
    ("public.up_b", "1|u 2|base"),
    ("s.up1", "1|s 2|s"),
    ("public.ur_b", "1|u 2|base"),
    ("s.ur1", "1|s 2|s"),
    ("public.de_b", "2|base"),
    ("s.de1", "1|s 2|s"),
    ("public.mg_b", "1|base 2|base"),
    ("s.mg1", "1|m 2|s 3|m"),
    ("public.sb_b", "1|base 2|do 47|src"),
    ("s.sb1", "1|s 2|s 27|sub 31|do"),
    ("SELECT count(*) FROM public.after_all", "1"),
];

#[test]
fn a_view_of_public_takes_the_writes_with_s_first() {
    replays_to("first", &[EVERY_VERB, S_FIRST, NO_KEY]);
}

#[test]
fn a_view_of_public_takes_the_writes_with_s_first_and_keys() {
    replays_to("first-key", &[EVERY_VERB, S_FIRST, KEYED]);
}

#[test]
fn a_view_of_public_takes_the_writes_with_public_first() {
    replays_to("last", &[EVERY_VERB, PUBLIC_FIRST, NO_KEY]);
}

#[test]
fn a_view_of_public_off_the_path_takes_the_writes() {
    replays_to("only", &[EVERY_VERB, S_FIRST, NO_KEY]);
}

#[test]
fn a_view_of_public_off_the_path_takes_the_writes_with_keys() {
    replays_to("only-key", &[EVERY_VERB, S_FIRST, KEYED]);
}

#[test]
fn triggers_and_rules_of_the_view_run_with_s_first() {
    replays_to("triggers-first", &[TRIGGERS]);
}

#[test]
fn triggers_and_rules_of_a_view_off_the_path_run() {
    replays_to("triggers-only", &[TRIGGERS]);
}

#[test]
fn nested_statements_write_through_the_view_with_s_first() {
    replays_to("nested", &[NESTED]);
}

#[test]
fn a_stacked_view_writes_its_last_base_with_s_first() {
    replays_to("stack-first", &[STACK]);
}

#[test]
fn a_stacked_view_off_the_path_writes_its_last_base() {
    replays_to("stack-only", &[STACK]);
}

#[test]
fn a_table_named_as_the_inner_view_takes_what_910_gave_it() {
    replays_to("stack-table-last", &[STACK_TABLE]);
}

/// The path is `s`, which has nothing named `uv`: the write is refused as it
/// is online, and the log does not open.
#[test]
fn a_view_of_public_no_path_schema_shadows_stays_out_of_reach() {
    start_refuses(&fixture("alone"), "relation \"uv\" does not exist");
}

/// A directory's files, by name, with what they hold.
fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found: Vec<_> = (std::fs::read_dir(dir).unwrap())
        .map(|f| f.unwrap().path())
        .map(|p| (p.clone(), std::fs::read(&p).unwrap()))
        .collect();
    found.sort();
    found
}

/// The log makes a trigger while the path does not reach its function, which
/// 9.1.0 took: the start stops, names the statement and changes no file.
#[test]
fn a_trigger_whose_function_the_path_does_not_reach_stops_the_start() {
    let dir = fixture("switches");
    let before = files(&dir);
    let said = start_refuses(&dir, "function lg() does not exist");
    assert!(
        said.contains("CREATE TRIGGER m1 AFTER INSERT ON mv"),
        "{said}"
    );
    assert!(files(&dir) == before, "the directory changed");
}

#[test]
fn a_view_owner_with_the_rights_on_the_base_writes_it() {
    let reads: Reads = &[
        ("public.t_b", "1|y 3|m"),
        ("s.v", ""),
        ("SELECT count(*) FROM public.after_all", "1"),
    ];
    replays_to("owner-granted", &[reads]);
}

#[test]
fn a_view_owner_without_rights_on_the_base_stops_the_start() {
    start_refuses(
        &fixture("owner-namesake"),
        "permission denied for table t_b",
    );
}

#[test]
fn a_view_owner_without_rights_on_the_table_written_stops_the_start() {
    start_refuses(
        &fixture("owner-wrong-grant"),
        "permission denied for table w1",
    );
}
