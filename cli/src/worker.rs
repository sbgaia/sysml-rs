//! Answer check requests from standard input within one process.
use crate::check::CheckError;
use crate::output;
use serde_json::json;
use std::ffi::OsString;
use std::io::{self, BufRead};
use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;

const HELP: &str = "\
sysml-cli check-worker

Experimental. Read one request per line from standard input until it ends, and
write one line of JSON to standard output for each, in the same order.

A request is a JSON array with the arguments of one check command, without the
word check. JSON output is implied, and any other --format is refused:

  [\"--library\", \"library\", \"--workers\", \"4\", \"model.sysml\"]

The response is the report of 'sysml-cli check --format json':

  {\"diagnostics\":[...]}

A request that cannot be decoded, has wrong usage or fails internally receives

  {\"error\":\"...\"}

and the next request is still answered. An empty line is such a request.
Arguments are taken literally, without a shell. Relative paths start at the
directory of this process. Every request reads its files again.

Responses do not carry the exit status of check. With --all, it is 2 if a code
is read, encoding, lexical, syntax or construction, otherwise 1 if a severity is
error, and 0 without either.

Exit status:
  0  The input ended. Failed requests do not change this.
  2  Wrong usage, or the input or output failed.";

pub(super) fn run(mut args: impl Iterator<Item = OsString>) -> Result<ExitCode, String> {
    if let Some(arg) = args.next() {
        if args.next().is_none() && (arg == "--help" || arg == "-h") {
            return output(HELP).map(|()| ExitCode::SUCCESS);
        }
        return Err("Usage: sysml-cli check-worker < REQUESTS".into());
    }
    serve(io::stdin().lock(), check, |message| {
        output(json!({ "error": message }))
    })
}

fn serve(
    mut input: impl BufRead,
    mut check: impl FnMut(Vec<OsString>) -> Result<(), CheckError>,
    mut refuse: impl FnMut(String) -> Result<(), String>,
) -> Result<ExitCode, String> {
    let mut line = Vec::new();
    loop {
        line.clear();
        let length = input
            .read_until(b'\n', &mut line)
            .map_err(|e| format!("standard input: {e}"))?;
        if length == 0 {
            return Ok(ExitCode::SUCCESS);
        }
        // A successful check has already written its own line.
        match request(&line)
            .map_err(CheckError::Failed)
            .and_then(&mut check)
        {
            Ok(()) => {}
            Err(CheckError::Failed(message)) => refuse(message)?,
            // The line may be incomplete, so nothing can follow it.
            Err(CheckError::Output(message)) => return Err(format!("standard output: {message}")),
        }
    }
}

fn check(args: Vec<OsString>) -> Result<(), CheckError> {
    // The report is written last, so a panic leaves no partial line behind.
    panic::catch_unwind(AssertUnwindSafe(|| crate::check::attempt(args.into_iter())))
        .unwrap_or_else(|_| Err("internal error, see standard error".into()))
        .map(|_| ())
}

// Follow the option syntax of check only as far as needed to keep every
// response on one JSON line. Check itself reports all other wrong usage.
fn request(line: &[u8]) -> Result<Vec<OsString>, String> {
    let args: Vec<String> = serde_json::from_slice(line)
        .map_err(|e| format!("expected a JSON array of strings: {e}"))?;
    let mut formatted = false;
    let mut rest = args.iter().map(String::as_str);
    while let Some(arg) = rest.next() {
        match arg {
            "-h" | "--help" => return Err("use 'sysml-cli check --help' for help".into()),
            "--format" => {
                if rest.next().is_some_and(|format| format != "json") {
                    return Err("check-worker supports only --format json".into());
                }
                formatted = true;
            }
            "--library" | "--workers" => {
                rest.next();
            }
            "--" => break,
            _ => {}
        }
    }
    let mut full = Vec::with_capacity(args.len() + 2);
    if !formatted {
        full.extend(["--format", "json"].map(OsString::from));
    }
    full.extend(args.into_iter().map(OsString::from));
    Ok(full)
}

#[cfg(test)]
mod tests {
    use super::{request, serve, CheckError};

    #[test]
    fn only_a_failed_write_stops_the_worker() {
        let input = b"bad\n[\"failed\"]\n[\"good\"]\n[\"partial\"]\nbad\n[\"good\"]\n";
        let mut checked = Vec::new();
        let mut refused = Vec::new();
        let result = serve(
            &input[..],
            |args| {
                let name = args.last().unwrap().to_str().unwrap().to_owned();
                checked.push(name.clone());
                match name.as_str() {
                    "failed" => Err(CheckError::Failed(name)),
                    "partial" => Err(CheckError::Output(name)),
                    _ => Ok(()),
                }
            },
            |message| {
                refused.push(message);
                Ok(())
            },
        );
        assert_eq!(result.unwrap_err(), "standard output: partial");
        assert_eq!(checked, ["failed", "good", "partial"]);
        // The malformed line and the failed check, but not the partial report.
        assert_eq!(refused.len(), 2, "{refused:?}");
        assert_eq!(refused[1], "failed");
    }

    #[test]
    fn json_output_is_implied_and_enforced() {
        for (line, expected) in [
            (r#"["a.sysml"]"#, &["--format", "json", "a.sysml"][..]),
            (
                r#"["a.sysml","--format","json"]"#,
                &["a.sysml", "--format", "json"],
            ),
            // Values and paths after the separator are not options.
            (
                r#"["--library","--help","--","--format","pretty"]"#,
                &[
                    "--format",
                    "json",
                    "--library",
                    "--help",
                    "--",
                    "--format",
                    "pretty",
                ],
            ),
            // Check explains the missing value.
            (r#"["--format"]"#, &["--format"]),
        ] {
            assert_eq!(request(line.as_bytes()).unwrap(), expected, "{line}");
        }
        for line in [
            r#"["--format","pretty","a.sysml"]"#,
            r#"["--format","json","--format","compact"]"#,
            r#"["a.sysml","--help"]"#,
            r#"["--workers","1","-h"]"#,
        ] {
            assert!(request(line.as_bytes()).is_err(), "{line}");
        }
    }
}
