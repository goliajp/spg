//! What a commit changes, as the precommit tier selects by it.

use crate::crategraph::CrateGraph;
use std::path::Path;

/// The files this commit changes against HEAD. The hook computes them
/// from the index where the commit is made and passes them in
/// `SPG_CHANGED_FILES` (one per line): a testbed's own HEAD is wherever
/// it was last left, so its `git diff` would name far more.
///
/// # Errors
/// git failures only.
pub fn changed_files(root: &Path) -> Result<Vec<String>, String> {
    let listed = match std::env::var("SPG_CHANGED_FILES") {
        Ok(v) => v,
        Err(_) => crate::steps::sh(root, "git diff --name-only HEAD")?,
    };
    Ok(listed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect())
}

/// Files that change what every crate builds with.
const WORKSPACE_WIDE: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain",
    "rust-toolchain.toml",
];

/// Workspace crates touched by the commit, mapped through the crate
/// graph's directory table. A change to the workspace manifest, the lock
/// file or the toolchain touches every crate.
///
/// # Errors
/// git failures only; an empty diff is Ok(empty).
pub fn changed_crates(root: &Path, graph: &CrateGraph) -> Result<Vec<String>, String> {
    Ok(crates_of(&changed_files(root)?, graph))
}

/// The crates `files` fall in.
#[must_use]
pub fn crates_of(files: &[String], graph: &CrateGraph) -> Vec<String> {
    if files.iter().any(|f| WORKSPACE_WIDE.contains(&f.as_str())) {
        return graph.dirs.keys().cloned().collect();
    }
    let mut hits: Vec<String> = Vec::new();
    for file in files {
        for (name, dir) in &graph.dirs {
            // `crates/spg-sql` must not claim `crates/spg-sqlx/…`.
            let inside = file
                .strip_prefix(dir.as_str())
                .is_some_and(|r| r.starts_with('/'));
            if inside && !hits.contains(name) {
                hits.push(name.clone());
            }
        }
    }
    hits.sort();
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph() -> CrateGraph {
        let mut g = CrateGraph::default();
        for (n, d) in [
            ("spg-sql", "crates/spg-sql"),
            ("spg-sqlx", "crates/spg-sqlx"),
        ] {
            g.dirs.insert(n.into(), d.into());
        }
        g
    }

    #[test]
    fn a_directory_claims_only_its_own_files() {
        let files = vec!["crates/spg-sqlx/src/lib.rs".to_string()];
        assert_eq!(crates_of(&files, &graph()), ["spg-sqlx"]);
    }

    #[test]
    fn the_lock_file_touches_every_crate() {
        let files = vec!["Cargo.lock".to_string()];
        assert_eq!(crates_of(&files, &graph()), ["spg-sql", "spg-sqlx"]);
    }
}
