//! Exercise library and model caches across independent CLI processes.
#![cfg(unix)]

use serde_json::Value;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};

const LIBRARY: &str = "package Supply { package Cell; }";
const MODEL: &str = "package Device { alias battery for Supply::Cell; }";

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("sysml-cli-{}-{name}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        let dir = Self(path);
        dir.write("supply.sysml", LIBRARY);
        dir.write("device.sysml", MODEL);
        dir
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(self.0.join(file), text).unwrap();
    }

    fn entry(&self) -> PathBuf {
        self.snapshot("cache")
    }

    fn snapshot(&self, folder: &str) -> PathBuf {
        let mut files = fs::read_dir(self.0.join(folder))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "bin"));
        let only = files.next().expect("expected a snapshot");
        assert!(files.next().is_none());
        only
    }

    fn cli(&self, cached: bool) -> Command {
        let cache = if cached {
            self.0.join("cache")
        } else {
            PathBuf::new()
        };
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_sysml-cli"));
        cmd.current_dir(&self.0)
            .env("SYSML_RS_CACHE_DIR", cache)
            .env("HOME", &self.0)
            .env_remove("SYSML_LIBRARY")
            .env_remove("SYSML_LIBRARY_CACHE")
            .env_remove("XDG_CACHE_HOME");
        cmd
    }

    fn library(&self, args: &[&str]) -> String {
        let out = self.cli(true).arg("library").args(args).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn run(&self, cached: bool, flags: &[&str]) -> Output {
        self.cli(cached)
            .args(["check", "--format", "json", "--library", "supply.sysml"])
            .args(flags)
            .arg("device.sysml")
            .output()
            .unwrap()
    }

    fn compare(&self, exit: i32, flags: &[&str]) -> Value {
        let expected = self.run(false, flags);
        assert_eq!(expected.status.code(), Some(exit), "{expected:?}");
        assert_eq!(self.run(true, flags), expected);
        assert_eq!(self.run(true, flags), expected);
        serde_json::from_slice::<Value>(&expected.stdout).unwrap()["diagnostics"].take()
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn backdate(path: &std::path::Path) -> SystemTime {
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    old
}

#[test]
fn edits_reuse_only_the_library() {
    let dir = Workspace::new("edits");
    dir.write("device.sysml", "package Previous { package Local; }");
    assert!(dir.run(false, &[]).status.success());
    assert!(!dir.0.join(".cache").exists());
    assert!(!dir.0.join("cache").exists());
    dir.compare(0, &[]);

    // A hit leaves the existing file intact even when the model changes.
    let cache = dir.entry();
    let bytes = fs::read(&cache).unwrap();
    let old = backdate(&cache);
    dir.write(
        "device.sysml",
        "package Device { alias stale for Previous::Local; }",
    );
    let missing = dir.compare(1, &[]);
    assert_eq!(missing[0]["code"], "unresolved-name");
    dir.write("device.sysml", MODEL);
    dir.compare(0, &[]);
    assert_eq!(fs::metadata(&cache).unwrap().modified().unwrap(), old);

    assert_eq!(fs::read(dir.entry()).unwrap(), bytes);
    dir.write("supply.sysml", "package Supply { package Pack; }");
    assert_eq!(dir.compare(1, &[])[0]["code"], "unresolved-name");
    assert_ne!(fs::read(dir.entry()).unwrap(), bytes);
    dir.write("supply.sysml", LIBRARY);
    dir.compare(0, &[]);
}

#[test]
fn duplicate_spans_and_library_findings_survive_reuse() {
    let dir = Workspace::new("findings");
    dir.write(
        "supply.sysml",
        "package Supply { package Cell; part x : Missing; }",
    );
    let source = "package Device {\r\n package Tray;\r\n package Tray;\r\n}";
    dir.write("device.sysml", source);
    let duplicates = dir.compare(1, &[]);
    assert_eq!(duplicates[0]["code"], "validateNamespaceDistinguishibility");
    assert_eq!(duplicates[0]["severity"], "error");
    assert_eq!(duplicates[0]["line"], 3);
    assert_eq!(duplicates[0]["start_byte"], source.rfind("Tray").unwrap());
    assert_eq!(duplicates[0]["related"][0]["line"], 2);
    let snapshot = dir.snapshot("cache/models");
    let old = backdate(&snapshot);
    assert_eq!(dir.compare(1, &["--warnings-as-errors"]), duplicates);
    let all = dir.compare(1, &["--include-libraries"]);
    assert!(all
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["file"] == "supply.sysml" && d["code"] == "unresolved-name"));
    assert_eq!(dir.compare(1, &[]), duplicates);
    assert_eq!(fs::metadata(snapshot).unwrap().modified().unwrap(), old);
}

#[test]
fn syntax_rejections_skip_semantic_checks() {
    let dir = Workspace::new("rejection");
    dir.compare(0, &[]);
    dir.write("device.sysml", "package Device { part x : Missing; ");
    assert_eq!(dir.compare(2, &[])[0]["code"], "syntax");
    dir.write("supply.sysml", "package Supply {");
    let rejected = dir.compare(2, &[]);
    assert_eq!(rejected.as_array().unwrap().len(), 2);
    assert_eq!(rejected[0]["file"], "supply.sysml");
    assert_eq!(rejected[1]["file"], "device.sysml");
}

#[test]
fn corrupt_entry_is_replaced_from_source() {
    let dir = Workspace::new("corrupt");
    dir.compare(0, &[]);
    let cache = dir.entry();
    let mut bytes = fs::read(&cache).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&cache, &bytes).unwrap();
    // Force a model miss so the CLI consults the damaged library.
    dir.write("device.sysml", &format!("{MODEL}\n"));
    dir.compare(0, &[]);
    assert_ne!(fs::read(&cache).unwrap(), bytes);
}

#[test]
fn prepare_keeps_independent_ordered_library_sets() {
    let dir = Workspace::new("sets");
    dir.write("extra.sysml", "package Extra;");
    assert!(dir.library(&["status"]).contains("entries=0"));
    dir.library(&["prepare", "supply.sysml", "--workers", "2"]);
    let first = dir.entry();
    let original = fs::read(&first).unwrap();
    let status = dir.library(&["status"]);
    assert!(status
        .trim()
        .ends_with(&format!("entries=1 bytes={}", original.len())));
    let old = backdate(&first);

    dir.library(&["prepare", "extra.sysml"]);
    dir.compare(0, &[]);
    assert_eq!(fs::metadata(&first).unwrap().modified().unwrap(), old);
    assert_eq!(fs::read(&first).unwrap(), original);
    assert!(dir.library(&["status"]).contains("entries=2"));

    dir.library(&["prepare", "supply.sysml", "extra.sysml"]);
    dir.library(&["prepare", "extra.sysml", "supply.sysml"]);
    assert!(dir.library(&["status"]).contains("entries=4"));

    // Even a plausible name does not make an unrelated file ours to remove.
    let other = format!("cache/sysml-library-{}.bin", "0".repeat(64));
    dir.write(&other, "keep");
    dir.write("cache/notes.txt", "keep");
    assert_eq!(dir.library(&["clear"]).trim(), "cleared=4");
    assert_eq!(fs::read(dir.0.join(other)).unwrap(), b"keep");
    assert_eq!(fs::read(dir.0.join("cache/notes.txt")).unwrap(), b"keep");
    assert!(!first.exists());
    assert!(dir.library(&["status"]).contains("entries=0 bytes=0"));
    assert_eq!(dir.library(&["clear"]).trim(), "cleared=0");
}

#[test]
fn prepare_requires_a_readable_library_and_an_enabled_cache() {
    let dir = Workspace::new("prepare");
    dir.write("broken.sysml", "package Broken {");
    for (enabled, paths) in [
        (true, None),
        (true, Some("broken.sysml")),
        (true, Some("absent.sysml")),
        (false, Some("supply.sysml")),
    ] {
        let out = dir
            .cli(enabled)
            .args(["library", "prepare"])
            .args(paths)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(!out.stderr.is_empty());
    }
    assert!(dir.library(&["status"]).contains("entries=0"));
    let out = dir
        .cli(true)
        .env("SYSML_LIBRARY", "supply.sysml")
        .args(["library", "prepare"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(dir.library(&["status"]).contains("entries=1"));
    let off = dir.cli(false).args(["library", "status"]).output().unwrap();
    assert!(off.status.success(), "{off:?}");
    assert_eq!(off.stdout, b"directory=disabled entries=0 bytes=0\n");
    let out = dir.cli(false).args(["library", "clear"]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(dir.entry().is_file());
}

#[test]
fn model_only_rechecks_current_bytes_and_renders_fresh_snippets() {
    let dir = Workspace::new("model-only");
    let check = |cached, format| {
        dir.cli(cached)
            .args(["check", "--format", format, "device.sysml"])
            .output()
            .unwrap()
    };
    let compare = |format, code| {
        let expected = check(false, format);
        assert_eq!(expected.status.code(), Some(code), "{expected:?}");
        assert_eq!(check(true, format), expected);
        assert_eq!(check(true, format), expected);
        expected
    };
    let path = dir.0.join("device.sysml");
    dir.write("device.sysml", "package X {\r\n part x : Missing;\r\n}");
    let missing = compare("json", 1);
    let entry = dir.snapshot("cache/models");
    let old = backdate(&entry);
    let pretty = compare("pretty", 1);
    assert!(String::from_utf8_lossy(&pretty.stderr).contains("part x : Missing;"));
    assert_eq!(fs::metadata(&entry).unwrap().modified().unwrap(), old);

    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    dir.write("device.sysml", "package X {\r\n part x : Another;\r\n}");
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert_ne!(compare("json", 1).stdout, missing.stdout);
    let snapshot = fs::read(&entry).unwrap();
    dir.write("device.sysml", "package X {");
    compare("pretty", 2);
    assert_eq!(fs::read(&entry).unwrap(), snapshot);
    dir.write("device.sysml", "package X;");
    compare("json", 0);
    assert_ne!(fs::read(&entry).unwrap(), snapshot);
}

#[test]
fn project_cache_does_not_follow_a_directory_symlink() {
    let dir = Workspace::new("project-symlink");
    fs::create_dir(dir.0.join(".git")).unwrap();
    let outside = dir.0.join("unrelated");
    fs::DirBuilder::new().mode(0o700).create(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, dir.0.join(".sysml-cache")).unwrap();
    dir.compare(0, &[]);
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    assert!(dir.snapshot("cache/models").is_file());
}

#[test]
fn edits_recheck_names_in_unchanged_files_and_restore_after_rejection() {
    let dir = Workspace::new("recheck");
    let flags = ["--workers", "2", "catalog.sysml"];
    dir.write("supply.sysml", "package Supply { part def Cell; }");
    let catalog = "package Catalog { package Cell; }";
    let device =
        "package Device {\r\n alias battery for Catalog::Cell;\r\n part spare : Supply::Cell; }";
    dir.write("catalog.sysml", catalog);
    dir.write("device.sysml", device);
    dir.compare(0, &flags);
    let whole = dir.snapshot("cache/models");
    let sources = whole.with_extension("sources");
    assert!(sources.is_file());

    // Only the supplier changes. The old name in the consumer must become unresolved.
    dir.write("catalog.sysml", "package Catalog { package Pack; }");
    let missing = dir.compare(1, &flags);
    assert_eq!(missing[0]["file"], "device.sysml");
    assert_eq!(missing[0]["line"], 2);
    assert_eq!(missing[0]["code"], "unresolved-name");

    // A malformed edit must not cause semantic findings or replace the bound model.
    let bound = fs::read(&whole).unwrap();
    dir.write("catalog.sysml", "package Catalog {\r\n package Pack;");
    let issues = dir.compare(2, &flags);
    for issue in issues.as_array().unwrap() {
        assert_eq!(issue["file"], "catalog.sysml");
        assert_eq!(issue["code"], "syntax");
    }
    assert_eq!(fs::read(&whole).unwrap(), bound);
    dir.write("catalog.sysml", catalog);
    dir.compare(0, &flags);

    // Updating the other file must not retain old diagnostic offsets.
    let renamed = device.replace("Supply::Cell", "Supply::Lost");
    dir.write("device.sysml", &renamed);
    let missing = dir.compare(1, &flags);
    let moved = format!("// Δ\r\n{renamed}");
    dir.write("device.sysml", &moved);
    let changed = dir.compare(1, &flags);
    assert_eq!(changed[0]["line"], 4);
    assert_eq!(changed[0]["element"], "Device::spare");
    assert_eq!(
        changed[0]["start_byte"].as_u64().unwrap() - missing[0]["start_byte"].as_u64().unwrap(),
        "// Δ\r\n".len() as u64
    );
}

#[test]
fn cached_syntax_keeps_the_correct_file_bytes_for_pretty_errors() {
    let dir = Workspace::new("pretty-syntax");
    let pretty = |enabled| {
        dir.cli(enabled)
            .args([
                "check",
                "--format",
                "pretty",
                "--library",
                "supply.sysml",
                "a.kerml",
                "device.sysml",
            ])
            .output()
            .unwrap()
    };
    dir.write("a.kerml", "package A;");
    assert!(pretty(true).status.success());
    dir.write("device.sysml", "package Device {\r\n part broken : ;\r\n}");
    let expected = pretty(false);
    assert_eq!(expected.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&expected.stderr).contains("part broken : ;"));
    assert_eq!(pretty(true), expected);
    dir.write("a.kerml", "package B;");
    assert_eq!(pretty(true), expected);
    dir.write("a.kerml", "package A {");
    let rejected = pretty(false);
    assert_eq!(rejected.status.code(), Some(2));
    assert_eq!(pretty(true), rejected);
    assert_eq!(pretty(true), rejected);
}

#[test]
fn discovery_gaps_and_library_checks_do_not_publish_partial_snapshots() {
    let dir = Workspace::new("bypass");
    dir.write("first.sysml", "package First {");
    dir.write("device.sysml", "package Device { part broken : ; }");
    let issues = dir.compare(2, &["first.sysml", "absent.sysml"]);
    let files: Vec<_> = issues
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["file"].as_str().unwrap())
        .collect();
    assert_eq!(files, ["first.sysml", "absent.sysml", "device.sysml"]);
    assert_eq!(issues[1]["code"], "read");
    dir.write("first.sysml", "package First;");
    dir.write("device.sysml", MODEL);
    dir.compare(0, &["--include-libraries", "first.sysml"]);
    assert!(!dir.0.join("cache").exists());
}
