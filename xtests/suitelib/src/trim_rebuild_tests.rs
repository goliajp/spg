//! `trim-debug-target.sh` empties the pre-commit copy's `target/debug`
//! and rebuilds what two timed steps compile. A selection that differs
//! from the step's own leaves the step cold inside its budget.

use crate::config::Manifest;

const TRIM: &str = include_str!("../../../scripts/trim-debug-target.sh");

/// The script's cargo commands with this subcommand.
fn trim_runs(subcommand: &str) -> Vec<&'static str> {
    TRIM.lines()
        .map(str::trim)
        .filter(|l| l.starts_with(&format!("cargo {subcommand} ")))
        .collect()
}

#[test]
fn the_rebuild_uses_the_clippy_steps_command() {
    let runs = trim_runs("clippy");
    assert_eq!(runs.len(), 1, "{runs:?}");
    let quoted = format!("\n        \"{}\",\n", runs[0]);
    assert!(include_str!("steps.rs").contains(&quoted), "{quoted}");
}

#[test]
fn the_rebuild_uses_the_slt_smoke_steps_build() {
    let m = Manifest::parse(include_str!("../../suite.toml")).expect("manifest");
    let steps = m.tier("precommit");
    let slt = steps.iter().find(|s| s.name == "slt-smoke").expect("step");
    let build = slt.cmd.as_deref().and_then(|c| c.split(" && ").next());
    assert_eq!(trim_runs("build"), [build.expect("a build comes first")]);
}
