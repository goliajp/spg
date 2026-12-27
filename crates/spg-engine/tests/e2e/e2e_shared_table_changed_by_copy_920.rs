//! 9.2.0 — a table that two catalogs share is only changed by copying it.
//!
//! A COMMIT finds out whether another block wrote a table by comparing
//! pointers: the catalog a copy was made from holds the table it had, so a
//! write must leave that one alone and put another in its place. Code that
//! writes through a shared pointer would break this without any other test
//! noticing.

use std::collections::BTreeMap;
use std::path::Path;

/// How often each source file of storage and engine holds `pattern`.
fn holding(pattern: &str) -> BTreeMap<String, usize> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut found = BTreeMap::new();
    let mut dirs = vec![
        crates.join("spg-storage/src"),
        crates.join("spg-engine/src"),
    ];
    let mut files = 0;
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                files += 1;
                let times = (std::fs::read_to_string(&path).unwrap())
                    .matches(pattern)
                    .count();
                if times > 0 {
                    let name = path.strip_prefix(crates).unwrap();
                    found.insert(name.to_string_lossy().replace('\\', "/"), times);
                }
            }
        }
    }
    assert!(files > 400, "only {files} source files were read");
    found
}

#[test]
fn no_source_writes_through_a_shared_pointer() {
    for pattern in ["get_mut_unchecked", "as *mut", ".cast_mut("] {
        assert_eq!(holding(pattern), BTreeMap::new(), "{pattern}");
    }
    // these change a value nobody else holds: a world, a segment of rows
    let unshared = [
        ("spg-engine/src/latched_update.rs", 2),
        ("spg-engine/src/world.rs", 2),
        ("spg-storage/src/persistent.rs", 1),
    ];
    assert_eq!(
        holding("Arc::get_mut"),
        BTreeMap::from(unshared.map(|(f, n)| (f.to_string(), n)))
    );
    // the way a table is written; were it not found, nothing above counts
    assert!(holding("Arc::make_mut").contains_key("spg-storage/src/lib.rs"));
}
