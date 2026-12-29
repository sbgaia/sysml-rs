"""Check the license and guide files in the public Rust packages.

Run `python scripts/check_crates.py` from anywhere after `cargo package`. In the
repository these files are symbolic links. A checkout without symbolic links has
short text files instead, and Cargo would package that text. A license file that is
not listed here is a problem too, so a removed license cannot return unnoticed.
"""
import argparse
from pathlib import Path
import sys
import tarfile
import tomllib

ROOT = Path(__file__).resolve().parent.parent
COMMON = {name: name for name in ("LICENSE-APACHE", "LICENSE-MIT")}
# Each entry maps a file in the package to its source in the repository.
EXTRA = {
    "sysml-rs": {"GUIDE.md": "docs/packages.md"},
    "sysml-rs-engine": {"GUIDE.md": "docs/engine.md"},
}


def public_packages(root=ROOT):
    """Return the version and the names of the packages that are not internal."""
    workspace = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]
    names = []
    for member in workspace["members"]:
        manifest = (root / member / "Cargo.toml").read_text(encoding="utf-8")
        package = tomllib.loads(manifest)["package"]
        if package.get("publish") is not False:
            names.append(package["name"])
    return workspace["package"]["version"], names


def find_problems(archive, package, version, root=ROOT):
    """Describe missing or changed files and unexpected license files in an archive."""
    if not archive.is_file():
        return [f"{archive.name} is missing."]
    problems = []
    expected = COMMON | EXTRA.get(package, {})
    prefix = f"{package}-{version}/"
    with tarfile.open(archive, "r:gz") as files:
        members = {member.name: member for member in files}
        for path in members:
            name = path.removeprefix(prefix)
            # Only top-level names count, because a source file may be called license.rs.
            if "/" not in name and name.upper().startswith(("LICENSE", "NOTICE", "THIRD_PARTY")) and name not in expected:
                problems.append(f"{archive.name} has an unexpected license file {name}.")
        for name, source in expected.items():
            member = members.get(prefix + name)
            if member is None or not member.isfile():
                problems.append(f"{archive.name} has no regular file {name}.")
            elif files.extractfile(member).read() != (root / source).read_bytes():
                problems.append(f"{name} in {archive.name} differs from {source}.")
    return problems


def main():
    parser = argparse.ArgumentParser(description="Check the legal and guide files in Rust packages.")
    parser.add_argument(
        "directory", type=Path, nargs="?", default=ROOT / "target" / "package",
        help="directory with the .crate files (default: target/package in the repository)",
    )
    directory = parser.parse_args().directory

    version, packages = public_packages()
    problems = [
        problem
        for package in packages
        for problem in find_problems(directory / f"{package}-{version}.crate", package, version)
    ]
    if problems:
        sys.exit("\n".join([*problems, "Package from a clean checkout with symbolic links."]))
    print(f"Checked the license and guide files in {len(packages)} packages.")


if __name__ == "__main__":
    main()
