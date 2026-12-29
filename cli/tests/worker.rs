//! Compare a persistent check process with independent one-shot checks.
#![cfg(unix)]

use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};

const LIBRARY: &str = "package Supply { package Cell; }";
const MODEL: &str = "package Device { alias battery for Supply::Cell; }";

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("sysml-worker-{}-{name}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        let dir = Self(path);
        dir.write("supply.sysml", LIBRARY);
        dir.write("device.sysml", MODEL);
        dir
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(self.0.join(file), text).unwrap();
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

    fn check(&self, args: &[&str]) -> Output {
        self.cli(false)
            .args(["check", "--format", "json"])
            .args(args)
            .output()
            .unwrap()
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Worker {
    process: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Worker {
    fn new(dir: &Workspace, cached: bool) -> Self {
        let mut process = dir
            .cli(cached)
            .arg("check-worker")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            input: process.stdin.take().unwrap(),
            output: BufReader::new(process.stdout.take().unwrap()),
            process,
        }
    }

    fn send(&mut self, line: &[u8]) -> String {
        self.input.write_all(line).unwrap();
        self.input.write_all(b"\n").unwrap();
        let mut response = String::new();
        self.output.read_line(&mut response).unwrap();
        assert!(response.ends_with('\n'), "{response:?}");
        response
    }

    fn check(&mut self, args: &[&str]) -> String {
        self.send(json!(args).to_string().as_bytes())
    }

    fn error(&mut self, line: &[u8]) -> String {
        let response: Value = serde_json::from_str(&self.send(line)).unwrap();
        let fields = response.as_object().unwrap();
        assert_eq!(fields.len(), 1, "{response}");
        fields["error"].as_str().unwrap().to_owned()
    }

    fn finish(self) {
        let Self {
            mut process,
            input,
            mut output,
        } = self;
        drop(input);
        let mut rest = String::new();
        output.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "");
        assert_eq!(process.wait().unwrap().code(), Some(0));
    }
}

#[test]
fn responses_match_one_shot_checks_across_edits() {
    for cached in [false, true] {
        let dir = Workspace::new(if cached { "cached" } else { "plain" });
        let mut worker = Worker::new(&dir, cached);
        let args = ["--library", "supply.sysml", "device.sysml"];
        for (file, text, exit) in [
            ("device.sysml", MODEL, 0),
            (
                "device.sysml",
                "package Device { alias battery for Supply::Lost; }",
                1,
            ),
            // Rejected input must not leave findings or names for later requests.
            ("device.sysml", "package Device {", 2),
            ("device.sysml", MODEL, 0),
            // An edited library must replace the resident one.
            ("supply.sysml", "package Supply { package Pack; }", 1),
            ("supply.sysml", "package Supply {", 2),
            ("supply.sysml", LIBRARY, 0),
            (
                "device.sysml",
                "package Device { package Tray; package Tray; }",
                1,
            ),
            (
                "device.sysml",
                "package A { package X; } package B { package X; }
                 package Device { private import A::*; private import B::*; alias ax for X; }",
                1,
            ),
        ] {
            dir.write(file, text);
            let expected = dir.check(&args);
            assert_eq!(expected.status.code(), Some(exit), "{expected:?}");
            let expected = String::from_utf8(expected.stdout).unwrap();
            assert_eq!(worker.check(&args), expected, "{text}");
            assert_eq!(worker.check(&args), expected, "{text}");
        }
        dir.write(
            "base.kerml",
            "standard library package Base { classifier Anything; feature things : Anything; }",
        );
        dir.write(
            "clash.kerml",
            "classifier A { feature x; } classifier B specializes A { feature x; }",
        );
        // Options and library sets of one request do not carry over to the next.
        for args in [
            &["--library", "supply.sysml"][..],
            &[
                "--warnings-as-errors",
                "--library",
                "base.kerml",
                "clash.kerml",
            ],
            &["--library", "base.kerml", "clash.kerml"],
            &["device.sysml"],
            &["--all", "--workers", "2", "supply.sysml", "device.sysml"],
            &["absent.sysml"],
        ] {
            let expected = dir.check(args);
            assert_eq!(worker.check(args).as_bytes(), expected.stdout, "{args:?}");
        }
        worker.finish();
    }
}

#[test]
fn bad_requests_do_not_stop_the_worker() {
    let dir = Workspace::new("bad");
    let mut worker = Worker::new(&dir, false);
    for line in [
        &b""[..],
        b"check device.sysml",
        b"{\"args\":[\"device.sysml\"]}",
        b"[\"device.sysml\"",
        b"[\"device.sysml\"] [\"device.sysml\"]",
        b"[\"device.sysml\", 1]",
        b"[\"\xff.sysml\"]",
        b"[\"--help\"]",
        b"[\"--format\",\"pretty\",\"device.sysml\"]",
    ] {
        assert!(!worker.error(line).is_empty());
    }
    // Wrong usage keeps the message of the one-shot command.
    for args in [&["--workers", "many"][..], &["--unknown"], &[]] {
        let expected = dir.check(args);
        assert_eq!(expected.status.code(), Some(2));
        let message = worker.error(json!(args).to_string().as_bytes());
        assert_eq!(format!("{message}\n").as_bytes(), expected.stderr);
    }
    assert_eq!(
        worker.check(&["supply.sysml"]),
        "{\"diagnostics\":[]}\n",
        "a valid request after bad ones"
    );
    worker.finish();
}

#[test]
fn arguments_are_literal_paths() {
    let dir = Workspace::new("literal");
    let mut worker = Worker::new(&dir, false);
    let name = "--odd $(touch made); name.sysml";
    dir.write(name, "package Odd;");
    assert_eq!(worker.check(&["--", name]), "{\"diagnostics\":[]}\n");
    assert!(!dir.0.join("made").exists());
    worker.finish();
}

#[test]
fn the_last_request_needs_no_line_break() {
    let dir = Workspace::new("last");
    let mut worker = Worker::new(&dir, false);
    worker.input.write_all(b"[\"supply.sysml\"]").unwrap();
    let Worker {
        mut process,
        input,
        mut output,
    } = worker;
    drop(input);
    let mut text = String::new();
    output.read_to_string(&mut text).unwrap();
    assert_eq!(text, "{\"diagnostics\":[]}\n");
    assert!(process.wait().unwrap().success());
}

#[test]
fn the_command_itself_takes_no_arguments() {
    let dir = Workspace::new("usage");
    let run = |args: &[&str]| {
        dir.cli(false)
            .arg("check-worker")
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let help = run(&["--help"]);
    assert!(help.status.success(), "{help:?}");
    assert!(!help.stdout.is_empty());
    let wrong = run(&["device.sysml"]);
    assert_eq!(wrong.status.code(), Some(2), "{wrong:?}");
    assert!(wrong.stdout.is_empty());
    let empty = run(&[]);
    assert!(empty.status.success(), "{empty:?}");
    assert!(empty.stdout.is_empty());
}
