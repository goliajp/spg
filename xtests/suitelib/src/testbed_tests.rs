//! The scripts that run a tier on another machine, against stand-ins for
//! the site's pick, sync, ssh and lock commands: what they do without
//! their configuration, and which tree the pre-commit hook lets grade.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const KEYS: [&str; 7] = [
    "SPG_TESTBED_PICK",
    "SPG_TESTBED_SYNC",
    "SPG_TESTBED_COPY",
    "SPG_TESTBED_DIR",
    "SPG_TESTBED_MARKER",
    "SPG_TESTBED_SSH",
    "SPG_TESTBED_LOCK",
];

/// A clone with the scripts committed, and beside it the directory the
/// stand-ins use as the runner's login directory.
struct Site {
    root: PathBuf,
}

impl Site {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir()
            .join("spg-tests")
            .join(format!("testbed-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["clone", "bin", "far"] {
            std::fs::create_dir_all(root.join(d)).expect("mkdir");
        }
        let site = Site { root };
        let scripts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts");
        site.ok(Command::new("cp").arg("-R").arg(scripts).arg("clone/"));
        site.write("clone/tracked.txt", "one\n");
        site.git(&["init", "-q"]);
        site.git(&["add", "-A"]);
        site.git(&["commit", "-q", "-m", "base"]);
        site.write("clone/tracked.txt", "two\n");
        site.git(&["add", "-A"]);

        // the layout check, told from outside whether it finds something
        site.stand_in(
            "cargo",
            "echo \"cargo $* on $(cat tracked.txt)\" >> \"$SITE/log\"; [ -z \"${LAYOUT_OFF:-}\" ]",
        );
        site.stand_in("pick", "echo \"pick $*\" >> \"$SITE/log\"; echo near-box");
        // leaves the marker the hook has to keep out of the far tree
        site.stand_in(
            "sync",
            "echo \"sync $*\" >> \"$SITE/log\"\n\
             mkdir -p \"$SITE/far/copy/target\"\n\
             echo synced > \"$SITE/far/copy/.synced-by\"\n\
             [ -z \"${STRAY:-}\" ] || echo stray > \"$SITE/far/copy/target/stray\"",
        );
        // the command is run here, in place of the login shell over there;
        // rsync's transport comes through it as well
        site.stand_in(
            "ssh",
            "while :; do case $1 in\n\
             -n) shift ;;\n\
             -o | -l) [ \"$1\" = -o ] || user=$2@; shift 2 ;;\n\
             *) break ;;\n\
             esac; done\n\
             echo \"ssh ${user:-}$1\" >> \"$SITE/log\"; shift\n\
             cd \"$SITE/far\" && exec bash -c \"$*\"",
        );
        site.stand_in(
            "lock",
            "echo \"graded $(git write-tree) $*\" >> \"$SITE/log\"\n\
             echo \"changed $SPG_CHANGED_FILES lock $SPG_TESTBED_LOCK\" >> \"$SITE/log\"",
        );
        site
    }

    fn write(&self, rel: &str, text: &str) {
        std::fs::write(self.root.join(rel), text).expect(rel);
    }

    fn stand_in(&self, name: &str, body: &str) {
        let rel = format!("bin/{name}");
        self.write(&rel, &format!("#!/usr/bin/env bash\n{body}\n"));
        self.ok(Command::new("chmod").arg("+x").arg(rel));
    }

    fn conf(&self, without: &[&str]) {
        let lines: Vec<String> = KEYS
            .iter()
            .filter(|k| !without.contains(k))
            .map(|k| {
                let v = match *k {
                    "SPG_TESTBED_PICK" => "pick --kind any".to_owned(),
                    "SPG_TESTBED_SYNC" => "sync".to_owned(),
                    "SPG_TESTBED_COPY" => "the-copy".to_owned(),
                    "SPG_TESTBED_DIR" => "copy".to_owned(),
                    "SPG_TESTBED_MARKER" => ".synced-by".to_owned(),
                    "SPG_TESTBED_SSH" => "far-box=x@y near-box=tester@near-box".to_owned(),
                    _ => self.root.join("bin/lock").display().to_string(),
                };
                format!("{k}={v}")
            })
            .collect();
        self.write("clone/.git/testbed.conf", &(lines.join("\n") + "\n"));
    }

    /// Only what is set here reaches the script: an operator's or a
    /// calling hook's environment would configure it.
    fn in_clone(&self, program: &str) -> Command {
        let path = std::env::var("PATH").expect("PATH");
        let mut c = Command::new(program);
        c.current_dir(self.root.join("clone"))
            .env_clear()
            .env(
                "PATH",
                format!("{}:{path}", self.root.join("bin").display()),
            )
            .env("HOME", &self.root)
            .env("SITE", &self.root)
            .env("SPG_PRECOMMIT_MAX_WAIT", "0");
        c
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self
            .in_clone("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .expect("git");
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn ok(&self, c: &mut Command) {
        let status = c.current_dir(&self.root).status().expect("spawn");
        assert!(status.success(), "{c:?}: {status}");
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.root.join("log")).unwrap_or_default()
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Ended non-zero, before starting anything, with one line on stderr that
/// names every key in `missing` and none of the others.
fn assert_stopped(site: &Site, what: &str, out: &Output, missing: &[&str]) {
    let err = text(&out.stderr);
    assert!(!out.status.success(), "{what} went on: {err}");
    assert_eq!(err.lines().count(), 1, "{what}: {err}");
    for k in KEYS {
        assert_eq!(err.contains(k), missing.contains(&k), "{what}, {k}: {err}");
    }
    assert_eq!(site.log(), "", "{what} started something");
}

#[test]
fn without_a_configuration_key_nothing_starts() {
    let site = Site::new("unconfigured");
    let hook = |site: &Site| {
        let out = site.in_clone("scripts/hooks/pre-commit").output();
        out.expect("hook")
    };
    let out = hook(&site);
    assert_stopped(&site, "no file", &out, &KEYS);
    assert!(text(&out.stderr).contains(".git/testbed.conf"), "{out:?}");
    for key in KEYS {
        site.conf(&[key]);
        assert_stopped(&site, key, &hook(&site), &[key]);
    }
    site.conf(&["SPG_TESTBED_LOCK"]);
    let stops = |what: &str, command: &mut Command| {
        let out = command.output().expect(what);
        assert_stopped(&site, what, &out, &["SPG_TESTBED_LOCK"]);
        // `set -u` gives a like line, but only after the marker is made
        let target = site.root.join("clone/target");
        assert!(!target.exists(), "{what} created target");
    };
    let on_a_runner = [
        "scripts/testbed-gate-runner.sh lint",
        "scripts/testbed-suite-runner.sh precommit",
        "scripts/trim-debug-target.sh .",
    ];
    let from_here = [
        "scripts/suite.sh prerelease --on-testbed",
        "scripts/suite.sh --result",
        "scripts/test-on-testbed.sh lint",
        "scripts/test-on-testbed.sh --detach lint",
        "scripts/test-on-testbed.sh --result",
    ];
    for cmd in from_here.into_iter().chain(on_a_runner) {
        stops(cmd, site.in_clone("bash").args(["-c", cmd]));
    }
    for cmd in on_a_runner {
        let mut run = site.in_clone("bash");
        run.args(["-c", cmd]).env("SPG_TESTBED_LOCK", "");
        stops(&format!("{cmd}, empty value"), &mut run);
    }
}

#[test]
fn the_hook_grades_the_commits_tree_on_the_picked_runner() {
    let site = Site::new("equal");
    site.conf(&[]);
    let out = site.in_clone("scripts/hooks/pre-commit").output();
    let out = out.expect("hook");
    let log = site.log();
    assert!(out.status.success(), "{out:?}\n{log}");
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines[0], "cargo fmt --all -- --check on two");
    assert_eq!(
        lines[1],
        "pick --kind any --platform macos-arm64 --max-wait 300"
    );
    assert!(lines.contains(&"sync near-box --name the-copy"), "{log}");
    let ssh: Vec<_> = lines.iter().filter(|l| l.starts_with("ssh ")).collect();
    assert!(ssh.iter().all(|l| **l == "ssh tester@near-box"), "{log}");
    let tree = site.git(&["write-tree"]);
    assert!(log.contains(&format!("graded {tree} heavy ")), "{log}");
    let lock = site.root.join("bin/lock");
    assert!(
        log.contains(&format!("changed tracked.txt lock {}\n", lock.display())),
        "{log}"
    );
}

#[test]
fn the_hook_takes_a_value_from_the_environment_first() {
    let site = Site::new("environment");
    site.conf(&["SPG_TESTBED_COPY"]);
    let mut hook = site.in_clone("scripts/hooks/pre-commit");
    hook.env("SPG_TESTBED_COPY", "named-here")
        .env("SPG_TESTBED_SSH", "near-box=other@near-box");
    let out = hook.output().expect("hook");
    let log = site.log();
    assert!(out.status.success(), "{out:?}\n{log}");
    assert!(log.contains("sync near-box --name named-here\n"), "{log}");
    assert!(log.contains("ssh other@near-box\n"), "{log}");
}

#[test]
fn the_hook_refuses_a_far_tree_that_is_not_the_commits() {
    let site = Site::new("differs");
    site.conf(&[]);
    let mut hook = site.in_clone("scripts/hooks/pre-commit");
    let out = hook.env("STRAY", "1").output().expect("hook");
    let (log, said) = (site.log(), text(&out.stdout));
    assert!(!out.status.success(), "{said}\n{log}");
    let tree = site.git(&["write-tree"]);
    assert!(
        said.contains(&format!("this commit is {tree}\n")),
        "{said}\n{log}"
    );
    assert!(!log.contains("graded "), "{log}");
    // both platforms were asked before the commit was refused
    assert!(log.contains("--platform linux-x86_64 "), "{log}");
}

#[test]
fn the_hook_refuses_a_layout_that_is_off_before_a_pick() {
    let site = Site::new("layout");
    site.conf(&[]);
    // what is staged is judged, not the file as it is now
    site.write("clone/tracked.txt", "three\n");
    let mut hook = site.in_clone("scripts/hooks/pre-commit");
    let out = hook.env("LAYOUT_OFF", "1").output().expect("hook");
    assert!(!out.status.success(), "{out:?}");
    assert!(
        text(&out.stderr).contains("cargo fmt --check failed on the staged files"),
        "{out:?}"
    );
    assert_eq!(site.log(), "cargo fmt --all -- --check on two\n");
}
