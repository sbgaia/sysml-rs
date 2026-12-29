# Working on sysml-rs

`sysml-rs` parses, checks, evaluates and edits SysML v2 and KerML models from Rust, Python and the command line.
This page is for first-time contributors and coding agents. Read [CONTRIBUTING.md](CONTRIBUTING.md) before you start.

## Find the right crate

- `syntax` parses text, `model` stores elements and `semantics` binds names, derives relationships and edits.
- `evaluation` computes values, `validation` reports findings and `json` reads and writes models.
- `engine` adds convenience methods and `sysml` is the single dependency most Rust users need.
- `cli` and `python` expose the same behavior to other users. Fix shared behavior in the crate that owns it.

The [crate guide](docs/engine.md#choose-your-crates) lists the package names.

## Design the API

- Choose the simplest design that is correct. Add an abstraction only when current code needs it.
- Write idiomatic Rust and keep items private unless a user needs them. Each public item is a promise to keep.
- Think about compatibility before a new API ships. Ask how it could gain an option or a case without breaking callers.
- Use `Result` for operations that can fail. Report model violations as diagnostics the caller can inspect.
- Leave a working API alone when the only reason to change it is a newer convention.
- Make the common task short in Rust and Python. Use names from the standard, in snake case for properties.
- Use comments to explain why the code does something surprising.

## Follow the SysML standard

- Start from [SysML 2.0](https://www.omg.org/spec/SysML/2.0) and [KerML 1.0](https://www.omg.org/spec/KerML/1.0).
  Cite the clause or constraint name in the pull request when you change language behavior.
- Another tool's output is useful evidence, but it does not replace the text of the standard.
- Document a deliberate difference in [Checking](docs/checking.md#where-the-answers-differ-from-the-standard) or
  [Known limits](docs/limits.md).
- Report a question as undecided when information is missing. Never guess a clean result.
- Write diagnostics for the person editing the model. Say what is wrong, where it is and what to try next.

## Test your change

Run the affected crate’s tests first, for example `cargo test -p sysml-rs-semantics`.
Then run the [workspace checks](CONTRIBUTING.md#make-a-change), including the Python example for binding changes.

Test what a user sees. Cover valid and invalid input. Add a failing test before fixing a bug.
Update the guides and [changelog](CHANGELOG.md) when behavior changes.

## Commits and pull requests

- Work on a branch and open the pull request against `main`. Solve one problem in each pull request.
- Leave out unrelated formatting, renames and version bumps. Keep each commit focused on one change.
- Use [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/) with a short imperative subject and no final
  period. Examples are `feat(python): add unit lookup` and `fix(syntax): accept empty package bodies`.
- Other useful types are `docs`, `test`, `refactor`, `perf`, `build`, `ci` and `chore`.
- Mark a breaking change with `!`, as in `feat(json)!: rename the source field`, and describe the migration in the body.
- Explain why the change is needed, what changes for users and which commands you ran. Say what you could not test.
- If an agent helped, the human author still owns the whole diff. They should understand it and answer reviewers themselves.
- Use models you wrote or may share. Remove confidential names, values, tokens and local paths from files and logs.
