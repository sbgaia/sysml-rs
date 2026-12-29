# Contributing

## Report a bug

Open an issue with the parser bug or installation form. A short model that shows the problem helps most.
Issues are public, so remove proprietary or confidential material first. Rename elements, replace values and
drop everything the problem does not need. Check logs for user names, paths and tokens too.

Look at [Known limits](docs/limits.md) and
[where the checks differ from the standard](docs/checking.md#where-the-answers-differ-from-the-standard)
if a result surprises you. Report it anyway if you are unsure.

## Make a change

You need Rust 1.95 or later. Changes to the Python package also need Python 3.13 or 3.14.
The [crate guide](docs/engine.md#choose-your-crates) shows where each part lives.

Run these commands from the repository root before you open a pull request.

```sh
cargo test
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
```

`cargo test` also runs the Rust examples in `docs/engine.md` and `docs/packages.md`. For Python changes,
[install the package](README.md#python) again and run `python examples/build_drone.py`.

The crates link to the guides and license files with symbolic links. On Windows, turn on Developer Mode and clone
with `git clone -c core.symlinks=true`. Otherwise Git writes short text files in their place, and `cargo test`
skips the examples in the guides without an error. CI tests them on every platform.

- Keep a pull request to one topic and say what it changes for users.
- Add a small test for a bug fix. Use a model you wrote yourself or one you may share.
- Update the documentation and [CHANGELOG.md](CHANGELOG.md) when behavior changes.
- Read [How the parser works](docs/parser.md) before you change the syntax or how it becomes model elements.
  Test the syntax crate with its `compact-expressions` feature too.

By submitting original code you agree to license it under both the [MIT License](LICENSE-MIT) and the
[Apache License 2.0](LICENSE-APACHE). Name the source and license of any material you did not write.
For language changes, cite the relevant clause in [SysML 2.0](https://www.omg.org/spec/SysML/2.0) or [KerML 1.0](https://www.omg.org/spec/KerML/1.0).

## Prepare a release

These steps build and check local files. They upload nothing. Use Linux, macOS or a Windows checkout with symbolic
links, because Cargo copies the linked license and guide files into the packages.

1. Set the same version in `pyproject.toml` and under `[workspace.package]` in `Cargo.toml`. The crates depend on
   each other at one exact version. Change every `version = "=..."` under `[workspace.dependencies]` to match, then
   run `cargo update --workspace` to refresh `Cargo.lock`.
2. Give the version a date in [CHANGELOG.md](CHANGELOG.md).
3. Review any new dependency licenses. The binary release scripts use [cargo-about](https://github.com/EmbarkStudios/cargo-about)
   and [its configuration](scripts/about.toml) to collect the original license texts. They check coverage against
   Cargo's runtime dependencies for the native target. If a license is missing, inspect the crate before changing
   the configuration. Keep all copyright statements and any additional notices the dependency requires.
4. Run the checks above from a clean checkout.
5. Build the Rust packages in `target/package` and check their license and guide files. The internal Python
   crate stays out.

   ```sh
   cargo package --workspace --exclude sysml-python
   python scripts/check_crates.py
   ```

   Cargo warns that it leaves out the examples `rename` and `frame_mass`. This is intended, because they live in the
   shared `examples` directory and run only from a checkout.

   A package can only be released after the packages it depends on. The order is `sysml-rs-syntax`,
   `sysml-rs-model`, `sysml-rs-semantics`, `sysml-rs-evaluation`, `sysml-rs-validation`, `sysml-rs-json`,
   `sysml-rs-engine`, `sysml-rs` and `sysml-rs-cli`.

6. Install the release tools. Build the CLI archive once per platform and the wheel once per supported
   Python version, 3.13 and 3.14, one at a time in each checkout.

   ```sh
   cargo install cargo-about --version 0.9.3 --features cli
   python -m pip install "maturin>=1.10,<2"
   python scripts/build_cli.py --out dist
   python scripts/build_wheel.py --out dist
   maturin sdist --out dist
   ```

   Distribute the whole CLI zip. It and the wheel include `LICENSE-THIRD-PARTY` for dependencies and
   `LICENSE-RUST.html` from the Rust toolchain for the standard library. The source packages carry only
   the project licenses. Keep plain Cargo and maturin builds for local use.
7. Install each wheel in a new virtual environment and run `python -I examples/build_drone.py`.
8. Inspect the archives for license coverage, private paths, models and other files that do not belong there.

## Release from GitHub Actions

The [Release workflow](.github/workflows/release.yml) runs only on manual dispatch. A push, a tag or a successful CI
run alone cannot publish. Run it on `main` with **Publish** unchecked to rehearse without credentials. It runs the
full CI suite and saves the nine crates, six wheels, Python source distribution and three CLI archives for seven days.
The native targets are Linux x86-64, macOS Apple silicon and Windows x86-64. Review the checksums in the job summary.

### One-time setup

In **Settings → Environments**, create the following environments. Set each to **Selected branches and tags**,
allow only tags matching `v*.*.*`, and require a reviewer. Protect version tags against modification and deletion.
GitHub can create an unprotected environment automatically if it is missing, so configure these before the first release.

| Environment | Setup |
| --- | --- |
| `crates-io` | Add the **environment secret** `CARGO_REGISTRY_TOKEN` from [crates.io](https://crates.io/settings/tokens). The first release needs permission to publish new crates. Subsequent releases need permission to update all nine names. |
| `pypi` | Add a [pending Trusted Publisher](https://pypi.org/manage/account/publishing/) for project `sysml-rs`, owner `sbgaia`, repository `sysml-rs`, workflow `release.yml` and environment `pypi`. For an existing project use its Publishing settings. No PyPI secret is needed. |
| `github-release` | The workflow uses the job's built-in GitHub token to attach CLI archives and SHA-256 checksums. |

### Publish a reviewed version

1. Complete the local checks above. Use a heading such as `## 0.1.0 (2026-12-29)` in the changelog with the actual
   release date. Merge to `main`, wait for CI and rehearse the release.
2. Tag the reviewed commit with `v` followed by the exact workspace version. Push that tag. Use the GitHub CLI
   from this repository to run the workflow on the tag, for example `gh workflow run release.yml --ref v0.1.0 -f publish=true`.
3. Review the new run's artifacts before approving the deployment jobs. Cargo publishes first. The first release takes
   about 41 extra minutes to respect the [new-crate limit](https://crates.io/docs/rate-limits). PyPI receives the
   tested wheels and source archive. GitHub Releases receives the CLI archives.

If a deployment fails, inspect the registry and **re-run failed jobs** in the same run to reuse the checked files.
The Cargo step skips only byte-identical published crates and stops on a mismatched or yanked version. Wait for any
reported rate limit before retrying. If PyPI received only part of a release, compare file hashes and resolve the
partial upload before retrying. A registry upload cannot be rolled back by deleting the tag.
