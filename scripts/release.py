"""Shared checks for release archives."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parent.parent


def run(*command, **options):
    try:
        return subprocess.run(command, cwd=ROOT, check=True, **options).stdout
    except FileNotFoundError:
        sys.exit(f"Cannot find {Path(command[0]).name}. See CONTRIBUTING.md for release tools.")
    except subprocess.CalledProcessError as error:
        sys.exit(f"{Path(command[0]).name} failed with exit code {error.returncode}.")


def build_directories():
    """Return (directory, label) pairs, with every directory before its subdirectories."""
    home = Path.home()
    cargo = os.environ.get("CARGO", "cargo")
    rustc = os.environ.get("RUSTC", "rustc")
    metadata = json.loads(run(
        cargo, "metadata", "--no-deps", "--locked", "--format-version", "1",
        stdout=subprocess.PIPE, encoding="utf-8",
    ))
    sysroot = run(rustc, "--print", "sysroot", stdout=subprocess.PIPE, encoding="utf-8")
    found = {}
    for label, directory in {
        "home": home,
        "cargo": os.environ.get("CARGO_HOME") or home / ".cargo",
        "rustup": os.environ.get("RUSTUP_HOME") or home / ".rustup",
        "sysroot": sysroot.strip(),
        "workspace": ROOT,
        "target": metadata["target_directory"],
        # Cargo reports this separate directory since version 1.91.
        "build": metadata.get("build_directory") or metadata["target_directory"],
    }.items():
        # Tools may follow symbolic links, so handle both spellings.
        path = os.path.abspath(ROOT / directory)
        for spelling in (path, os.path.realpath(path)):
            if os.path.dirname(spelling) != spelling:  # Skip / and C:\.
                found.setdefault(spelling, label)
    return sorted(found.items(), key=lambda item: len(item[0]))


def rust_flags(environment, directories):
    """Append the remaps to the flags in the environment, encoded for Cargo."""
    encoded = environment.get("CARGO_ENCODED_RUSTFLAGS")
    if encoded is None:
        flags = environment.get("RUSTFLAGS", "").split()
    else:
        flags = encoded.split("\x1f") if encoded else []
    # The last matching remap wins in rustc, so subdirectories must come last.
    flags += [f"--remap-path-prefix={path}=/remapped/{label}" for path, label in directories]
    # Unlike RUSTFLAGS, this encoding allows spaces in paths.
    return "\x1f".join(flags)


def find_leaks(path_to_zip, directories, windows=os.name == "nt"):
    """Describe the leaks in a release archive without repeating the directories."""
    def normalize(data):
        return re.sub(rb"[\\/]+", b"/", data).lower() if windows else data

    patterns = []
    for directory, label in directories:
        path = normalize(os.fsencode(directory))
        pattern = re.escape(path)
        if path.count(b"/") == 1 and path.startswith(b"/"):
            # A root such as /io also occurs within unrelated paths like src/io.
            pattern = rb"(?<![\w.-])" + pattern + b"/"
        patterns.append((re.compile(pattern), label))

    leaks = []
    with ZipFile(path_to_zip) as archive:
        for entry in archive.infolist():
            name = normalize(entry.filename.encode())
            data = normalize(archive.read(entry))
            for pattern, label in patterns:
                if pattern.search(name):
                    leaks.append(f"A file name contains the {label} directory.")
                elif pattern.search(data):
                    leaks.append(f"{Path(entry.filename).name} contains the {label} directory.")
    return leaks


def rustc_print(key):
    return run(os.environ.get("RUSTC", "rustc"), "--print", key,
               stdout=subprocess.PIPE, encoding="utf-8").strip()


def host():
    return rustc_print("host-tuple")


def render_notices(report, dependencies):
    """Match each runtime dependency to its actual license text, including attribution."""
    covered = set()
    sections = []
    for license in report["licenses"]:
        names = set()
        authors = []
        for usage in license["used_by"]:
            crate = usage["crate"]
            key = f'{crate["name"]} v{crate["version"]}'
            if key not in dependencies:
                continue
            names.add(key)
            # sha1_smol's copyright statement refers to a separate file.
            if crate["name"] == "sha1_smol":
                path = Path(crate["manifest_path"]).with_name("AUTHORS")
                authors.append("AUTHORS\n" + path.read_text(encoding="utf-8").strip())
        if not names:
            continue
        heading = ", ".join(sorted(names))
        # A generic SPDX fallback may omit the original copyright holder.
        if not license["source_path"] or not license["text"].strip():
            sys.exit(f"Missing original license text for {heading}. Check scripts/about.toml.")
        covered.update(names)
        sections.append("\n\n".join([heading, license["text"].strip(), *authors]))
    if not covered or covered != dependencies:
        sys.exit("Incomplete license coverage. Missing " + ", ".join(sorted(dependencies - covered)))
    return ("Third-party Rust dependencies\n\n" + "\n\n".join(sorted(sections)) + "\n").encode()


def notices(member):
    """Generate notices for the same locked native target as the release build."""
    cargo = os.environ.get("CARGO", "cargo")
    target = host()
    manifest = f"{member}/Cargo.toml"
    run(cargo, "fetch", "--locked")
    report = json.loads(run(
        cargo, "about", "generate", "--frozen", "--fail", "--format", "json",
        "--config", "scripts/about.toml", "--manifest-path", manifest, "--target", target,
        stdout=subprocess.PIPE,
    ))
    tree = run(
        cargo, "tree", "--frozen", "--color", "never", "--manifest-path", manifest,
        "--target", target, "--edges", "normal,no-proc-macro", "--prefix", "none",
        stdout=subprocess.PIPE, encoding="utf-8",
    )
    workspace = json.loads(run(
        cargo, "metadata", "--locked", "--format-version", "1", "--no-deps",
        stdout=subprocess.PIPE,
    ))
    local = {p["name"] for p in workspace["packages"]}
    dependencies = {" ".join(line.split()[:2]) for line in tree.splitlines()
                    if line and line.split()[0] not in local}
    std = Path(rustc_print("sysroot")) / "share/doc/rust/COPYRIGHT-library.html"
    return {
        "LICENSE-THIRD-PARTY": render_notices(report, dependencies),
        "LICENSE-RUST.html": std.read_bytes(),
    }
