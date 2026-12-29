//! Compare checks that may reuse a clean result with ordinary checks.
#![cfg(unix)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

const LIBRARY: &str = "package Supply { package Cell; }";
const MODEL: &str = "package Device { alias battery for Supply::Cell; }";
const ARGS: [&str; 3] = ["--library", "supply.sysml", "device.sysml"];
const EMPTY: &[u8] = b"{\"diagnostics\":[]}\n";

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("sysml-clean-{}-{name}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        let dir = Self(path);
        dir.write("supply.sysml", LIBRARY);
        dir.write("device.sysml", MODEL);
        dir
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(self.0.join(file), text).unwrap();
    }

    fn cli(&self, cache: &str) -> Command {
        let cache = if cache.is_empty() {
            PathBuf::new()
        } else {
            self.0.join(cache)
        };
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_sysml-cli"));
        cmd.current_dir(&self.0)
            .env("SYSML_RS_CACHE_DIR", cache)
            .env("HOME", &self.0)
            .env_remove("SYSML_LIBRARY")
            .env_remove("SYSML_LIBRARY_CACHE")
            .env_remove("SYSML_TRY_CLEAN_CHECK")
            .env_remove("SYSML_TRY_PROFILE")
            .env_remove("XDG_CACHE_HOME");
        cmd
    }

    fn check(&self, setting: &str, format: &str, args: &[&str]) -> Output {
        self.cli("cache")
            .env("SYSML_TRY_CLEAN_CHECK", setting)
            .args(["check", "--format", format])
            .args(args)
            .output()
            .unwrap()
    }

    /// The names of the phases of one check.
    fn phases(&self, setting: &str, args: &[&str]) -> Vec<String> {
        let out = self
            .cli("cache")
            .env("SYSML_TRY_CLEAN_CHECK", setting)
            .env("SYSML_TRY_PROFILE", "1")
            .args(["check", "--format", "json"])
            .args(args)
            .output()
            .unwrap();
        String::from_utf8(out.stderr)
            .unwrap()
            .lines()
            .filter_map(|line| line.strip_prefix("sysml_profile name="))
            .map(|line| line.split_once(" us=").unwrap().0.to_owned())
            .collect()
    }

    fn hit(&self, args: &[&str]) -> bool {
        self.phases("1", args)
            .iter()
            .any(|n| n == "clean_check_hit")
    }

    /// Compare with an uncached check, twice so that the second could reuse it.
    fn compare(&self, exit: i32, args: &[&str]) {
        for format in ["json", "compact", "pretty"] {
            let expected = self
                .cli("")
                .args(["check", "--format", format])
                .args(args)
                .output()
                .unwrap();
            assert_eq!(expected.status.code(), Some(exit), "{expected:?}");
            for _ in 0..2 {
                assert_eq!(self.check("1", format, args), expected, "{args:?}");
            }
        }
    }

    fn markers(&self) -> Vec<PathBuf> {
        fs::read_dir(self.0.join("cache/checks")).map_or(Vec::new(), |files| {
            files.map(|file| file.unwrap().path()).collect()
        })
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn exact_repeats_skip_every_graph_and_keep_the_output() {
    let dir = Workspace::new("repeat");
    assert_eq!(dir.check("1", "json", &ARGS).stdout, EMPTY);
    assert_eq!(dir.markers().len(), 1);
    dir.compare(0, &ARGS);
    // Every format shares the marker.
    assert_eq!(dir.markers().len(), 1);
    // The marker needs none of the bound snapshots.
    for entry in fs::read_dir(dir.0.join("cache")).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            fs::remove_file(path).unwrap();
        }
    }
    fs::remove_dir_all(dir.0.join("cache/models")).unwrap();
    let phases = dir.phases("1", &ARGS);
    assert_eq!(
        phases,
        [
            "input_discover",
            "input_read",
            "clean_check_fingerprint",
            "clean_check_hit",
            "check_prepare_inclusive",
            "check_render",
            "check_total_inclusive",
        ]
    );
    assert!(!dir.0.join("cache/models").exists());
    // Another worker count shares the marker, other findings options do not.
    assert!(dir.hit(&["--workers", "2", ARGS[0], ARGS[1], ARGS[2]]));
    assert!(!dir.hit(&["--all", ARGS[0], ARGS[1], ARGS[2]]));
}

#[test]
fn reuse_is_opt_in_and_needs_an_enabled_cache() {
    let dir = Workspace::new("opt-in");
    for setting in ["", "0", "true"] {
        assert_eq!(dir.check(setting, "json", &ARGS).stdout, EMPTY);
    }
    assert!(dir.markers().is_empty());
    dir.check("1", "json", &ARGS);
    assert!(dir.hit(&ARGS));
    for setting in ["", "0"] {
        let phases = dir.phases(setting, &ARGS);
        assert!(!phases.iter().any(|name| name.starts_with("clean_check")));
        assert!(phases
            .iter()
            .any(|name| name == "model_exact_hit_inclusive"));
    }
    let off = dir
        .cli("")
        .env("SYSML_TRY_CLEAN_CHECK", "1")
        .env("SYSML_TRY_PROFILE", "1")
        .args(["check", "--format", "json"])
        .args(ARGS)
        .output()
        .unwrap();
    assert_eq!(off.stdout, EMPTY);
    assert!(!String::from_utf8_lossy(&off.stderr).contains("clean_check"));
    assert!(!dir.0.join(".cache").exists());
}

#[test]
fn edits_are_checked_even_with_an_old_modification_time() {
    let dir = Workspace::new("edits");
    dir.compare(0, &ARGS);
    for (file, original, edited) in [
        ("device.sysml", MODEL, MODEL.replace("Cell", "Lost")),
        ("supply.sysml", LIBRARY, LIBRARY.replace("Cell", "Pack")),
    ] {
        assert_eq!(original.len(), edited.len());
        let path = dir.0.join(file);
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        dir.write(file, &edited);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        assert!(!dir.hit(&ARGS));
        dir.compare(1, &ARGS);
        assert!(!dir.hit(&ARGS));
        dir.write(file, original);
        // The failed checks left the marker of the original alone.
        assert!(dir.hit(&ARGS));
        dir.compare(0, &ARGS);
    }
}

#[test]
fn findings_failures_and_other_checks_leave_no_marker() {
    let dir = Workspace::new("findings");
    dir.write(
        "tray.sysml",
        "package A { package X; } package B { package X; }
         package Tray { private import A::*; private import B::*; alias ax for X; }",
    );
    dir.write(
        "base.kerml",
        "standard library package Base { classifier Anything; feature things : Anything; }",
    );
    dir.write(
        "clash.kerml",
        "classifier A { feature x; } classifier B specializes A { feature x; }",
    );
    dir.write("duplicate.sysml", "package Tray { package A; package A; }");
    dir.write("broken.sysml", "package Broken {");
    dir.write("open.sysml", "package Open { alias a for Missing; }");
    for (exit, args) in [
        (1, &["--library", "supply.sysml", "tray.sysml"][..]),
        (0, &["--library", "base.kerml", "clash.kerml"]),
        (
            1,
            &[
                "--warnings-as-errors",
                "--library",
                "base.kerml",
                "clash.kerml",
            ],
        ),
        (1, &["--library", "supply.sysml", "duplicate.sysml"]),
        (1, &["--library", "supply.sysml", "open.sysml"]),
        (2, &["--library", "supply.sysml", "broken.sysml"]),
        (2, &["--library", "broken.sysml", "device.sysml"]),
        (2, &[ARGS[0], ARGS[1], ARGS[2], "absent.sysml"]),
        // Clean, but not models with libraries as context.
        (0, &["supply.sysml", "device.sysml"]),
        (0, &["--library", "supply.sysml"]),
        (0, &["--include-libraries", ARGS[0], ARGS[1], ARGS[2]]),
    ] {
        dir.compare(exit, args);
        assert!(dir.markers().is_empty(), "{args:?}");
    }
}

#[test]
fn a_damaged_marker_is_a_miss_and_is_replaced() {
    let dir = Workspace::new("damage");
    dir.check("1", "json", &ARGS);
    let marker = dir.markers().pop().unwrap();
    let intact = fs::read(&marker).unwrap();
    let mut damaged = intact.clone();
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(&marker, &damaged).unwrap();
    assert!(!dir.hit(&ARGS));
    assert_eq!(fs::read(&marker).unwrap(), intact);
    assert!(dir.hit(&ARGS));
}

#[test]
fn interrupted_marker_writes_recover() {
    let dir = Workspace::new("interrupted");
    dir.check("1", "json", &ARGS);
    let marker = dir.markers().pop().unwrap();
    let intact = fs::read(&marker).unwrap();
    let temp = marker.with_file_name(".sysml-check.tmp");
    for len in [0, 4, 8, 40, 72, intact.len() - 1] {
        // The copy keeps the private mode.
        fs::copy(&marker, &temp).unwrap();
        fs::write(&temp, &intact[..len]).unwrap();
        fs::write(&marker, &intact[..len]).unwrap();
        assert!(!dir.hit(&ARGS), "{len} bytes");
        assert_eq!(dir.markers(), std::slice::from_ref(&marker));
        assert_eq!(fs::read(&marker).unwrap(), intact);
        assert!(dir.hit(&ARGS), "{len} bytes");
    }

    // A file that is not ours stays, and the check still works.
    fs::write(&marker, "keep").unwrap();
    for _ in 0..2 {
        assert_eq!(dir.check("1", "json", &ARGS).stdout, EMPTY);
        assert!(!dir.hit(&ARGS));
    }
    assert_eq!(fs::read(&marker).unwrap(), b"keep");
}

#[test]
fn library_clear_removes_markers_without_counting_them() {
    let dir = Workspace::new("clear");
    let library = |command| {
        let out = dir.cli("cache").args(["library", command]).output();
        let out = out.unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    dir.check("1", "json", &ARGS);
    let marker = dir.markers().pop().unwrap();
    assert!(dir.hit(&ARGS));
    let notes = marker.with_file_name("notes.txt");
    fs::write(&notes, "keep").unwrap();
    assert!(library("status").contains("entries=1 "));
    assert_eq!(library("clear"), "cleared=1\n");
    assert!(library("status").contains("entries=0 bytes=0"));
    assert_eq!(dir.markers(), [notes]);
    // Bound models are not part of the library commands.
    assert!(dir.0.join("cache/models").is_dir());

    // The next check is cold and records its result again.
    assert!(!dir.hit(&ARGS));
    assert!(marker.is_file());
    assert!(dir.hit(&ARGS));

    // Markers are removed even if no library snapshot is left.
    for entry in fs::read_dir(dir.0.join("cache")).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            fs::remove_file(path).unwrap();
        }
    }
    assert_eq!(library("clear"), "cleared=0\n");
    assert!(!marker.exists());
}

#[test]
fn the_worker_never_uses_markers() {
    let dir = Workspace::new("worker");
    let mut worker = dir
        .cli("cache")
        .env("SYSML_TRY_CLEAN_CHECK", "1")
        .arg("check-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let request = b"[\"--library\",\"supply.sysml\",\"device.sysml\"]\n";
    worker.stdin.take().unwrap().write_all(request).unwrap();
    let out = worker.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, EMPTY);
    assert!(dir.markers().is_empty());
}
