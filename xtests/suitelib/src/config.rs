//! `xtests/suite.toml` — the manifest, parsed by hand.
//!
//! The file uses a deliberate TOML SUBSET: `[suite]`, repeated
//! `[[step]]`, `key = "string"` and `key = integer`. Anything else is
//! a loud error, not a guess — the manifest is a contract, and a
//! parser that shrugs at a typo'd section turns a missing step into a
//! silently thinner tier. Zero dependencies because this sits on the
//! precommit critical path (audit A13/D2).

#[derive(Debug, Default, Clone)]
pub struct SuiteMeta {
    pub current_pin_prefix: String,
    pub port_lo: u16,
    pub port_hi: u16,
    /// D20 — peak-RSS ceiling (MB) for suite-owned server processes.
    pub rss_ceiling_mb: u64,
}

#[derive(Debug, Default, Clone)]
pub struct Step {
    pub tier: String,
    pub name: String,
    pub implementation: String,
    pub cmd: Option<String>,
    pub budget_s: Option<u64>,
    /// D23/S4.6 — adjacent steps sharing a group value run
    /// concurrently; the ledger still records them in file order.
    pub group: Option<String>,
}

#[derive(Debug, Default)]
pub struct Manifest {
    pub meta: SuiteMeta,
    pub steps: Vec<Step>,
}

impl Manifest {
    /// Steps of one tier, in file order.
    #[must_use]
    pub fn tier(&self, tier: &str) -> Vec<&Step> {
        self.steps.iter().filter(|s| s.tier == tier).collect()
    }

    /// Parse the manifest subset.
    ///
    /// # Errors
    /// Any line that is not blank, a comment, one of the two known
    /// section headers, or a `key = value` inside a known section.
    pub fn parse(text: &str) -> Result<Self, String> {
        #[derive(PartialEq)]
        enum Sect {
            None,
            Suite,
            Step,
        }
        let mut out = Manifest::default();
        let mut sect = Sect::None;
        for (ln, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            match line {
                "[suite]" => {
                    sect = Sect::Suite;
                    continue;
                }
                "[[step]]" => {
                    sect = Sect::Step;
                    out.steps.push(Step::default());
                    continue;
                }
                _ => {}
            }
            if line.starts_with('[') {
                return Err(format!("suite.toml:{}: unknown section {line}", ln + 1));
            }
            let (key, val) = line
                .split_once('=')
                .ok_or_else(|| format!("suite.toml:{}: expected key = value", ln + 1))?;
            let (key, val) = (key.trim(), val.trim());
            let as_str = || -> Result<String, String> {
                val.strip_prefix('"')
                    .and_then(|v| v.strip_suffix('"'))
                    .map(str::to_string)
                    .ok_or_else(|| format!("suite.toml:{}: {key} wants a quoted string", ln + 1))
            };
            let as_int = || -> Result<u64, String> {
                val.parse()
                    .map_err(|_| format!("suite.toml:{}: {key} wants an integer", ln + 1))
            };
            match (&sect, key) {
                (Sect::Suite, "current_pin_prefix") => out.meta.current_pin_prefix = as_str()?,
                (Sect::Suite, "port_lo") => {
                    out.meta.port_lo = u16::try_from(as_int()?)
                        .map_err(|_| format!("suite.toml:{}: port_lo out of range", ln + 1))?;
                }
                (Sect::Suite, "port_hi") => {
                    out.meta.port_hi = u16::try_from(as_int()?)
                        .map_err(|_| format!("suite.toml:{}: port_hi out of range", ln + 1))?;
                }
                (Sect::Suite, "rss_ceiling_mb") => {
                    out.meta.rss_ceiling_mb = as_int()?;
                }
                (Sect::Step, k) => {
                    let step = out
                        .steps
                        .last_mut()
                        .ok_or_else(|| format!("suite.toml:{}: key before [[step]]", ln + 1))?;
                    match k {
                        "tier" => step.tier = as_str()?,
                        "name" => step.name = as_str()?,
                        "impl" => step.implementation = as_str()?,
                        "cmd" => step.cmd = Some(as_str()?),
                        "budget_s" => step.budget_s = Some(as_int()?),
                        "group" => step.group = Some(as_str()?),
                        other => {
                            return Err(format!("suite.toml:{}: unknown step key {other}", ln + 1));
                        }
                    }
                }
                (_, other) => {
                    return Err(format!(
                        "suite.toml:{}: key {other} outside a section",
                        ln + 1
                    ));
                }
            }
        }
        // Contract checks: every step fully named, external steps carry
        // a cmd, tiers restricted to the three known words.
        for s in &out.steps {
            if s.tier.is_empty() || s.name.is_empty() || s.implementation.is_empty() {
                return Err(format!("suite.toml: step {s:?} is missing tier/name/impl"));
            }
            if !matches!(s.tier.as_str(), "precommit" | "prerelease" | "full") {
                return Err(format!(
                    "suite.toml: unknown tier {} on step {}",
                    s.tier, s.name
                ));
            }
            if s.implementation == "external" && s.cmd.is_none() {
                return Err(format!("suite.toml: external step {} has no cmd", s.name));
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_real_manifest() {
        let text = include_str!("../../suite.toml");
        let m = Manifest::parse(text).expect("the checked-in manifest must parse");
        assert_eq!(m.meta.current_pin_prefix, "pin_v738_");
        assert_eq!((m.meta.port_lo, m.meta.port_hi), (25460, 25479));
        for tier in ["precommit", "prerelease", "full"] {
            assert!(!m.tier(tier).is_empty(), "{tier} has steps");
        }
        // Every external step has a cmd (enforced), and precommit's
        // nominal budgets sum under the hard cap with headroom (A1).
        let pre_sum: u64 = m.tier("precommit").iter().filter_map(|s| s.budget_s).sum();
        assert!(pre_sum <= 120, "precommit nominal sum {pre_sum} > 120");
    }

    #[test]
    fn loud_errors_not_guesses() {
        for (bad, needle) in [
            ("[server]\n", "unknown section"),
            ("x = 1\n", "outside a section"),
            (
                "[[step]]\ntier = \"precommit\"\nname = \"x\"\nimpl = \"external\"\n",
                "no cmd",
            ),
            (
                "[[step]]\ntier = \"nightly\"\nname = \"x\"\nimpl = \"internal\"\n",
                "unknown tier",
            ),
            ("[suite]\nport_lo = \"low\"\n", "wants an integer"),
        ] {
            let e = Manifest::parse(bad).expect_err(bad);
            assert!(e.contains(needle), "{bad:?} -> {e}");
        }
    }
}

/// v7.38.19 — the recorded-delta register, checked in both directions.
///
/// A "recorded delta" is a comment saying *we know this differs from
/// PostgreSQL and here is why*. There were seventeen of them and no
/// list, so nobody could read them all, and not one had been
/// re-measured since the day it was written.
///
/// Re-measuring the nine in `crates/*/src` against a live PG 18.4 found
/// one that no longer reproduced, one stated backwards, one already
/// closed, two open — and one nobody had recorded at all, in the
/// direction that matters most: SPG accepting `1::xid8` where PG
/// rejects it.
///
/// So the register is not documentation, it is a gate. A marker with no
/// row is red; a row whose marker has gone is red. A delta that cannot
/// be forgotten is one somebody eventually closes.
#[cfg(test)]
mod recorded_delta_register {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("workspace root")
            .to_path_buf()
    }

    /// Every `RD-n` a source comment claims, from the crates' `src/`
    /// trees only: a test may quote a delta while discussing it.
    fn ids_in_source(root: &Path) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut stack = vec![root.join("crates")];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in rd.filter_map(Result::ok) {
                let p = e.path();
                if p.is_dir() {
                    // `src` only — tests discuss deltas without owning them.
                    if p.file_name().is_some_and(|n| n == "tests" || n == "target") {
                        continue;
                    }
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let Ok(text) = std::fs::read_to_string(&p) else {
                        continue;
                    };
                    for line in text.lines() {
                        let t = line.trim_start();
                        if !t.starts_with("//") {
                            continue;
                        }
                        let mut rest = t;
                        while let Some(i) = rest.find("RD-") {
                            rest = &rest[i + 3..];
                            let n: String = rest.chars().take_while(char::is_ascii_digit).collect();
                            if !n.is_empty() {
                                out.insert(format!("RD-{n}"));
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// v7.39.11 — the register lives under `tmp/`, which is internal
    /// and not in the published tree.
    ///
    /// It moved there when the repository stopped carrying development
    /// and process material, and this reader was not moved with it, so
    /// the row has been red on every full run since — which is to say
    /// on none of them, because the two releases in between skipped the
    /// gate. `prod_ready` had this exact problem with the internal docs
    /// and answered it the same way: a check whose SOURCE is absent
    /// skips rather than fails, because a clone that never had the file
    /// is not a tree that lost its register.
    const REGISTER: &str = "tmp/docs/RECORDED_DELTAS.md";

    fn ids_in_register(root: &Path) -> Option<BTreeSet<String>> {
        let text = std::fs::read_to_string(root.join(REGISTER)).ok()?;
        let mut out = BTreeSet::new();
        let mut rest = text.as_str();
        while let Some(i) = rest.find("| RD-") {
            rest = &rest[i + 5..];
            let n: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if !n.is_empty() {
                out.insert(format!("RD-{n}"));
            }
        }
        Some(out)
    }

    #[test]
    fn every_marker_has_a_row_and_every_row_has_a_marker() {
        let root = root();
        let src = ids_in_source(&root);
        assert!(!src.is_empty(), "no RD- markers found — the scan is broken");
        let Some(reg) = ids_in_register(&root) else {
            // Say so rather than passing quietly: a skip nobody can see
            // is the same as no gate.
            println!("{REGISTER} is not in this tree — register check skipped");
            return;
        };

        let unlisted: Vec<&String> = src.difference(&reg).collect();
        assert!(
            unlisted.is_empty(),
            "a source comment records these deltas and {REGISTER} \
             does not list them: {unlisted:?}. Measure both engines and add a row."
        );

        // The other direction. A row whose marker has gone means the
        // delta was closed and the register kept announcing it — which
        // is how the compatibility matrix came to carry twenty-one
        // crosses for code that worked.
        let orphaned: Vec<&String> = reg
            .difference(&src)
            .filter(|id| {
                // Rows under "corrected by measurement" and "not
                // previously recorded" describe deltas with no marker on
                // purpose; they carry their own ids and are listed here.
                !matches!(id.as_str(), "RD-7" | "RD-8" | "RD-9" | "RD-10" | "RD-11")
            })
            .collect();
        assert!(
            orphaned.is_empty(),
            "{REGISTER} lists these deltas and no source comment \
             records them: {orphaned:?}. If they were closed, delete the rows."
        );
    }
}

/// v7.38.19 — a test's scratch directory belongs under one root.
///
/// 161 files built a unique path under `std::env::temp_dir().join("spg-tests")` per run
/// and none removed it. On the machine this was found on `$TMPDIR` had
/// reached 61,708 entries and 30 GB — and it was not only disk:
/// `spg-server` swept that directory at every start, so one `readdir`
/// took 95 seconds and every server an e2e test spawned waited a minute
/// and a half before it could listen. The failures read exactly like a
/// busy machine, and were put down to one.
///
/// They now go under `$TMPDIR/spg-tests/`, which makes the mess
/// removable in one pass. This keeps it that way: a bare
/// `std::env::temp_dir().join("spg-tests")` in a test is red.
#[cfg(test)]
mod test_scratch_root {
    use std::path::{Path, PathBuf};

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("workspace root")
            .to_path_buf()
    }

    #[test]
    fn no_test_writes_to_the_bare_temp_dir() {
        let mut offenders: Vec<String> = Vec::new();
        let mut stack = vec![root().join("crates"), root().join("xtests")];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in rd.filter_map(Result::ok) {
                let p = e.path();
                if p.is_dir() {
                    if p.file_name().is_some_and(|n| n == "target") {
                        continue;
                    }
                    stack.push(p);
                    continue;
                }
                if p.extension().is_none_or(|x| x != "rs") {
                    continue;
                }
                // `src/` is the product; it may use the temp directory
                // as an operator's temp directory, which is what
                // `SPG_TEMP_DIR` documents. This is about TESTS.
                let is_test = p.components().any(|c| c.as_os_str() == "tests")
                    || p.file_name().is_some_and(|n| n == "config.rs");
                if !is_test {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&p) else {
                    continue;
                };
                // v7.38.19 — the shared root may sit on the same line or
                // on the next, because rustfmt breaks a long chain:
                //
                //     let dir = std::env::temp_dir()
                //         .join("spg-tests")
                //         .join(format!(…));
                //
                // The first version compared only the rest of the same
                // line and called that correct code a violation. The
                // second version fixed the multi-line case and stopped
                // seeing the single-line one — caught by running BOTH
                // negative controls, which is the only reason this
                // paragraph is not describing a checker that passes
                // everything.
                //
                // So: join the call's line with the one after it and look
                // once. Two forms, one test.
                let lines: Vec<&str> = text.lines().collect();
                let needle = concat!("env::temp", "_dir()");
                for (i, line) in lines.iter().enumerate() {
                    let t = line.trim_start();
                    if t.starts_with("//") || !t.contains(needle) || t.contains("tmp_base") {
                        continue;
                    }
                    let next = lines.get(i + 1).map_or("", |l| l.trim());
                    let after = t.split_once(needle).map_or("", |(_, r)| r);
                    let joined = format!("{after} {next}");
                    if !joined.trim_start().starts_with(".join(\"spg-tests\")") {
                        offenders.push(format!("{}:{}", p.display(), i + 1));
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "these tests write scratch straight into $TMPDIR instead of \
             $TMPDIR/spg-tests — 161 files doing that reached 30 GB and made \
             every server start wait 95 seconds on one readdir:\n  {}",
            offenders.join("\n  ")
        );
    }

    /// v7.38.19 — and the other way of writing the same mistake.
    ///
    /// The check above scans for `env::temp_dir()`. The suite's own
    /// `run_tmp_dir` did not call it — it built `/tmp/spg-suite-<runid>`
    /// by hand — so the suite's run directories were exactly what the
    /// gate was written to stop and the gate could not see them. Found by
    /// reading a process listing during a run, not by the check.
    ///
    /// A literal `/tmp/spg` outside the shared root is red for the same
    /// reason: one `rm -rf` should collect everything a run leaves.
    #[test]
    fn nothing_builds_a_scratch_path_out_of_a_bare_tmp_literal() {
        let root = root();
        let mut offenders: Vec<String> = Vec::new();
        let mut stack = vec![root.join("crates"), root.join("xtests")];
        let needle = concat!("\"/tmp", "/spg");
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in rd.filter_map(Result::ok) {
                let p = e.path();
                if p.is_dir() {
                    if p.file_name().is_some_and(|n| n == "target") {
                        continue;
                    }
                    stack.push(p);
                    continue;
                }
                if p.extension().is_none_or(|x| x != "rs") {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&p) else {
                    continue;
                };
                for (i, line) in text.lines().enumerate() {
                    let t = line.trim_start();
                    if t.starts_with("//") || !t.contains(needle) {
                        continue;
                    }
                    if t.contains("/tmp/spg-tests") {
                        continue;
                    }
                    // A literal that never becomes a path on disk is not
                    // a leak. `parse_copy_intent("COPY t TO '/tmp/…'")`
                    // is a parser test asserting on a string, and the
                    // first version of this check called it a violation —
                    // the same over-broad reading that made the previous
                    // check red on four already-correct files.
                    //
                    // The signal is USE: a scratch path is built to be
                    // created, opened or handed to a process.
                    let creates = t.contains("PathBuf::from")
                        || t.contains("create_dir")
                        || t.contains("File::create")
                        || t.contains("write(")
                        || t.contains("remove_dir");
                    if !creates {
                        continue;
                    }
                    offenders.push(format!("{}:{}", p.display(), i + 1));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "these build a scratch path from a bare /tmp literal instead of \
             /tmp/spg-tests, which puts them outside the one directory a \
             cleanup can collect:\n  {}",
            offenders.join("\n  ")
        );
    }
}

/// v7.39.12 — the unit tier does not spawn a harness that carries no
/// tests.
///
/// `cargo test --workspace --lib --bins` selected 83 harnesses across
/// this workspace and **64 of them carried zero tests**. Sixty-two of
/// those were binary targets, and 56 of the 62 belonged to
/// `spg-bench-competitor` — the side-by-side benchmark harness whose
/// `main`s time SPG against PostgreSQL and MySQL, and whose manifest
/// already declares `test = false` for them.
///
/// It declares it and the flag overrode it: an explicit target
/// selector wins over the manifest. Measured on `heavy`, which the
/// manifest marks `test = false` — `--tests` selects it 0 times and
/// `--lib --bins` selects it once; over nine benchmark bins, 1 against
/// 9. Excluding the crate says the same thing in the place that is
/// honoured: 84 harnesses became 27, and the test count did not move
/// (1,206 before, 1,206 after).
///
/// This row asserts the SHAPE, in counts rather than seconds, so it
/// reads the same on any machine: the tier's own `unit` command must
/// exclude the benchmark crate, and no other step may reintroduce
/// `--bins` over the whole workspace.
///
/// Why it is worth a row: each harness is a process spawn, and a spawn
/// is only free on an idle machine. The tier measured 10,777 s on the
/// testbed while another workload on the same box held `syspolicyd` at
/// 90% CPU; a probe binary that took 99 s to launch under that load
/// runs in under a second when the queue is empty. None of that was
/// the tier's work — but the spawns are the part this repository can
/// decide not to make.
#[cfg(test)]
mod unit_tier_spawns {
    use std::path::{Path, PathBuf};

    fn gate_sh() -> String {
        let root: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("workspace root")
            .to_path_buf();
        std::fs::read_to_string(root.join("scripts/gate.sh")).expect("scripts/gate.sh")
    }

    /// v7.39.13 — the name says TEST because the code inspects test
    /// selections. It read `every_workspace_wide_selection` for one
    /// version while filtering for `cargo test`, and the clippy line
    /// it therefore never looked at selects different members from
    /// every other step in the tier. A name is a claim.
    ///
    /// That gap looked like the cause of the release tier's `e2e`
    /// step reading 3,911 s, and it is not — a row asserting the two
    /// families agree was written, went red on exactly that pair, and
    /// was then deleted, because the measurement refuted its premise:
    ///
    /// ```text
    ///   test selection, twice in a row       CONTROL     0 s
    ///   clippy --workspace (benchmark IN)              106 s
    ///   test selection again, right after                1 s
    /// ```
    ///
    /// Clippy runs workspace members under a wrapper, so its units
    /// are fingerprinted apart and its dependency work lands in check
    /// artefacts that a later `--tests` build does not need. A member
    /// set costs a rebuild when the SAME subcommand changes it — that
    /// is the 358 s / 11 s pair below — not when clippy and test
    /// disagree. Keeping the two aligned anyway would be a guard with
    /// no measured cost behind it.
    #[test]
    fn every_workspace_wide_test_selection_excludes_the_benchmark_crate() {
        let sh = gate_sh();
        let lines: Vec<&str> = sh
            .lines()
            .map(str::trim)
            .filter(|l| {
                !l.starts_with('#')
                    && (l.contains("cargo test") || l.contains("run-test-binaries.sh"))
                    && l.contains("--workspace")
            })
            .collect();
        assert!(
            !lines.is_empty(),
            "no workspace-wide test selection left in gate.sh — if the tier \
             stopped making one, delete this row and say why"
        );
        for l in &lines {
            assert!(
                l.contains("--exclude spg-bench-competitor"),
                "this line selects the benchmark crate's targets, which builds \
                 and runs harnesses carrying no tests: {l}"
            );
        }
    }

    /// v7.39.12 — and no step names a single package to run tests.
    ///
    /// Cargo resolves features over the SELECTED members, so a
    /// different member set is a different feature set and a full
    /// rebuild of the dependency graph. Measured on this workspace, the
    /// same command and the same tree:
    ///
    /// ```text
    ///   a selection never built here      358 s
    ///   the same one, already built        11 s
    ///   the fifteen harnesses, by hand     11 s
    /// ```
    ///
    /// The tier made a dozen differently shaped calls and paid that at
    /// every transition: `e2e` read 4,156 s of a 7,314 s tier while the
    /// tests inside it report 127 s. `scripts/run-test-binaries.sh`
    /// builds one selection and runs what it produced, filtered by
    /// package, so a step that wants only spg-server's harnesses does
    /// not force a rebuild to get them.
    ///
    /// The two exceptions carry their reason on the line: a build with
    /// a different FEATURE set is a different artefact and cannot be
    /// shared, however it is invoked.
    #[test]
    fn no_step_rebuilds_the_world_to_test_one_package() {
        // v7.40.3 — continuations are JOINED before the scan.
        //
        // The exemption is "a different feature set is a different
        // artefact", and it was tested one line at a time. A shell
        // command that wraps puts `-p spg-engine` on one line and
        // `--features perf-counters` on the next, and the rule then
        // reads the first half as an offender and the second half as
        // nothing at all. That is what happened the first time the
        // counter pins moved to their own profile: the invocation was
        // unchanged in substance and the pin went red on the line
        // break.
        //
        // The unit of the rule is the COMMAND. Joining trailing
        // backslashes makes the text match it.
        let raw = gate_sh();
        let mut joined: Vec<String> = Vec::new();
        let mut acc = String::new();
        for line in raw.lines() {
            let t = line.trim();
            if let Some(head) = t.strip_suffix('\\') {
                acc.push_str(head.trim_end());
                acc.push(' ');
            } else {
                acc.push_str(t);
                joined.push(core::mem::take(&mut acc));
            }
        }
        if !acc.is_empty() {
            joined.push(acc);
        }
        let offenders: Vec<&str> = joined
            .iter()
            .map(String::as_str)
            .filter(|l| !l.starts_with('#'))
            .filter(|l| l.contains("cargo test") && l.contains(" -p "))
            .filter(|l| !l.contains("--features"))
            .collect();
        assert!(
            offenders.is_empty(),
            "each of these names one package and so rebuilds the dependency \
             graph before it can run anything; use run-test-binaries.sh with \
             RUN_FILTER instead: {offenders:?}"
        );
    }

    /// v7.39.12 — the two clippy invocations select the same members.
    ///
    /// Clippy artefacts are per-selection like any others. Narrowing
    /// `clippy-changed` to the changed crates made that step 0.3 s and
    /// made the next release pay 765 s for `gate.sh lint`, which had
    /// been 3.1 s on an unchanged tree.
    ///
    /// v7.39.13 — and the reason is NOT that one replaces the other.
    /// Measured, both selections materialised, alternated with no
    /// change to the tree: 0 s, 0 s, 1 s, 0 s. Cargo keeps a set of
    /// artefacts per selection and they coexist. What costs is that
    /// each set rebuilds the same change SEPARATELY — one `touch` of
    /// `crates/spg-sql/src/lib.rs`, then:
    ///
    /// ```text
    ///   first selection            93 s
    ///   second, same change        94 s
    /// ```
    ///
    /// So a second member set does not evict anything; it doubles what
    /// every commit costs, forever. This row is here because that is
    /// invisible in either tier alone — each looks faster or slower on
    /// its own — and only the pair shows it.
    #[test]
    fn both_tiers_run_clippy_over_the_same_members() {
        let sh = gate_sh();
        let steps =
            std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/steps.rs"))
                .expect("src/steps.rs");
        // Only the flags that decide WHICH MEMBERS cargo builds. `-q`,
        // `--locked` and everything after the bare `--` do not.
        let members = |line: &str| -> String {
            let mut out: Vec<String> = Vec::new();
            let mut it = line.split_whitespace().peekable();
            while let Some(w) = it.next() {
                match w {
                    "--" => break,
                    "--workspace" | "--all-targets" | "--lib" | "--bins" | "--tests" => {
                        out.push(w.to_string());
                    }
                    "--exclude" | "-p" => {
                        if let Some(v) = it.next() {
                            out.push(format!("{w} {}", v.trim_matches('"')));
                        }
                    }
                    _ => {}
                }
            }
            out.sort();
            out.join(" ")
        };
        let from = |text: &str| -> Vec<String> {
            text.lines()
                .map(str::trim)
                .filter(|l| !l.starts_with("//") && !l.starts_with('#'))
                .filter(|l| l.contains("cargo clippy") && l.contains("--workspace"))
                .map(members)
                .collect()
        };
        let mut all = from(&sh);
        all.extend(from(&steps));
        assert!(
            all.len() >= 2,
            "expected a workspace clippy in gate.sh AND in steps.rs, found {}: {all:?}",
            all.len()
        );
        let first = &all[0];
        for m in &all[1..] {
            assert_eq!(
                m, first,
                "the two tiers select different members for clippy, so each \
                 rebuilds the other's artefacts: {all:?}"
            );
        }
    }

    /// v7.39.13 — every harness the e2e leg SKIPS is empty by
    /// construction under that profile.
    ///
    /// `run_e2e` passes `RUN_SKIP=perf_gate,slo_smoke` because those
    /// targets are `#![cfg(not(debug_assertions))]` and hold no tests
    /// in a debug build, while `run_gates` runs them in release where
    /// they do. Measured: nine such harnesses cost 222 s of the e2e
    /// step's 1,356 s and reported 0.00 s of tests between them, since
    /// the first execution of a freshly linked binary is assessed by
    /// the system whatever is inside it.
    ///
    /// A skip is a claim that nothing is lost. Delete the `cfg` line
    /// from one of those files and the claim silently stops being true,
    /// so this row checks the tree instead of trusting the name.
    /// Every `#[test]` in `file` (and, for a `main.rs`, in the files
    /// beside it) is ignored in debug builds, so a debug run executes none.
    fn every_test_is_release_only(file: &Path) -> bool {
        let files: Vec<PathBuf> = if file.ends_with("main.rs") {
            std::fs::read_dir(file.parent().expect("a directory"))
                .map(|d| d.flatten().map(|e| e.path()).collect())
                .unwrap_or_default()
        } else {
            vec![file.to_path_buf()]
        };
        files.iter().all(|f| {
            let text = std::fs::read_to_string(f).unwrap_or_default();
            let lines: Vec<&str> = text.lines().map(str::trim).collect();
            lines.iter().enumerate().all(|(i, l)| {
                *l != "#[test]"
                    || lines[i + 1..]
                        .iter()
                        .take_while(|n| !n.starts_with("fn ") && !n.starts_with("pub fn "))
                        .any(|n| {
                            n.starts_with("#[ignore")
                                || n.starts_with("#[cfg_attr(debug_assertions, ignore")
                        })
            })
        })
    }

    #[test]
    fn what_the_e2e_leg_skips_is_empty_in_this_profile() {
        let sh = gate_sh();
        let line = sh
            .lines()
            .map(str::trim)
            .find(|l| l.starts_with("RUN_SKIP=") && l.contains("run-test-binaries.sh e2e"))
            .expect("run_e2e must pass RUN_SKIP; if the skip is gone, delete this row");
        let list = line
            .split_whitespace()
            .next()
            .and_then(|w| w.strip_prefix("RUN_SKIP="))
            .expect("RUN_SKIP=<list>");
        let root: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("workspace root")
            .to_path_buf();
        for pattern in list.split(',') {
            let mut found = 0;
            for dir in ["crates"] {
                let Ok(crates) = std::fs::read_dir(root.join(dir)) else {
                    continue;
                };
                for c in crates.flatten() {
                    for candidate in [
                        c.path().join("tests").join(format!("{pattern}.rs")),
                        c.path().join("tests").join(pattern).join("main.rs"),
                    ] {
                        let Ok(text) = std::fs::read_to_string(&candidate) else {
                            continue;
                        };
                        found += 1;
                        assert!(
                            text.contains("#![cfg(not(debug_assertions))]")
                                || every_test_is_release_only(&candidate),
                            "{} is skipped by the e2e leg but is NOT gated out of debug \
                             builds, so those tests now run nowhere in that tier",
                            candidate.display()
                        );
                    }
                }
            }
            assert!(
                found > 0,
                "RUN_SKIP names `{pattern}` and no target by that name exists — \
                 the skip matches nothing, or the targets were renamed"
            );
        }
    }

    /// v7.39.12 — and the two tiers BUILD the same members for tests.
    ///
    /// This is the clippy row's twin: `precommit` built a narrow member
    /// set and `prerelease` built the workspace, so every commit
    /// compiled the same change twice.
    ///
    /// v7.39.13 — an earlier version of this comment said the two sets
    /// EVICTED each other and whichever ran second paid a full rebuild.
    /// That is not what happens, and the measurement is on the clippy
    /// row above: alternating two materialised selections over an
    /// unchanged tree costs 0 s. The pair of readings this was built on
    /// — 358 s "after a different selection" against 11 s "after the
    /// same one" — is the difference between a selection that had never
    /// been built here and one that had, not between evicted and
    /// warm.
    #[test]
    fn both_tiers_build_the_same_members_for_tests() {
        let steps =
            std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/steps.rs"))
                .expect("src/steps.rs");
        assert!(
            steps.contains(
                r#"pub const SHARED_MEMBERS: &str = " --workspace --exclude spg-bench-competitor";"#
            ),
            "the shared member set is named once, in steps.rs, and both tiers \
             use that name — a literal here is how the two drifted apart"
        );
        // Every rustc-building call in the precommit steps goes through
        // it; none names members of its own. Scanned by STATEMENT, not
        // by line: these are multi-line format strings, and the line
        // that says `run-test-binaries.sh` is not the line that says
        // which members — the first version of this row was fooled by
        // exactly that.
        let joined: String = steps
            .lines()
            .map(str::trim)
            .filter(|l| !l.starts_with("//"))
            .collect::<Vec<_>>()
            .join(" ")
            .replace('\\', " ");
        let offenders: Vec<String> = joined
            .split(';')
            .map(str::trim)
            .filter(|st| st.contains("run-test-binaries.sh") || st.contains("cargo test -q"))
            .filter(|st| !st.contains("SHARED_MEMBERS"))
            .map(|st| st.chars().take(90).collect())
            .collect();
        assert!(
            offenders.is_empty(),
            "these name their own members instead of the shared set, so every \
             commit compiles the same change once per set: {offenders:?}"
        );
    }

    #[test]
    fn the_binaries_that_do_carry_tests_are_named_here() {
        // Six binary targets carry tests and must keep running:
        // spg-server (108), spgctl (23), the oracle (8), perm (3) and
        // dogfood (2) runners, and sqllogictest (1). None of them is in
        // the benchmark crate, which is why excluding it costs nothing.
        // If one of them ever moves INTO that crate, this row is the
        // place that says the exclude has to be revisited.
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("workspace root")
            .to_path_buf();
        let manifest = std::fs::read_to_string(root.join("xbench/competitor/Cargo.toml"))
            .expect("xbench/competitor/Cargo.toml");
        for name in ["spg-server", "spgctl", "spg-oracle-runner", "sqllogictest"] {
            assert!(
                !manifest.contains(&format!("name = \"{name}\"")),
                "{name} carries tests and has moved into the crate the unit                  step excludes"
            );
        }
    }
}
