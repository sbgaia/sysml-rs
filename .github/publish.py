"""Plan or resume a release of the Rust workspace already tested by CI."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time
import tomllib
from urllib.error import HTTPError
from urllib.request import urlopen


def workspace():
    data = tomllib.loads(Path("Cargo.toml").read_text())["workspace"]
    project = tomllib.loads(Path("pyproject.toml").read_text())["project"]
    version = data["package"]["version"]
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version) or project["version"] != version:
        sys.exit("Set the same X.Y.Z version in Cargo.toml and pyproject.toml.")
    for dep in data["dependencies"].values():
        if "path" in dep and dep.get("version") != f"={version}":
            sys.exit(f"Pin {dep['package']} to ={version} in Cargo.toml.")
    # Check dependency order before the first irreversible upload.
    names = []
    for member in data["members"]:
        manifest = tomllib.loads(Path(member, "Cargo.toml").read_text())
        if manifest["package"].get("publish") is False:
            continue
        for key, dep in manifest.get("dependencies", {}).items():
            if isinstance(dep, dict) and dep.get("workspace"):
                required = data["dependencies"][key].get("package", key)
                if required not in names:
                    sys.exit(f"Move {required} before {member} in the workspace members.")
        names.append(manifest["package"]["name"])
    return version, names


def published(name):
    # All public names have the same sparse-index prefix.
    if not re.fullmatch("sysml-rs(-[a-z]+)?", name):
        sys.exit(f"Unexpected package {name}")
    try:
        with urlopen(f"https://index.crates.io/sy/sm/{name}", timeout=30) as response:
            return {entry["vers"]: entry for entry in map(json.loads, response)}
    except HTTPError as error:
        if error.code != 404:
            raise
    return {}


def plan(version, names, directory):
    pending = []
    for name in names:
        archive = directory / f"{name}-{version}.crate"
        checksum = hashlib.sha256(archive.read_bytes()).hexdigest()
        versions = published(name)
        existing = versions.get(version)
        if existing is None:
            pending.append((name, checksum, not versions))
        elif existing["yanked"] or existing["cksum"] != checksum:
            sys.exit(f"Published {name} {version} is yanked or differs from the checked file.")
        else:
            print(f"Already published and identical: {name} {version}")
    return pending


def upload(version, pending):
    if os.environ.get("GITHUB_REF") != f"refs/tags/v{version}":
        sys.exit("Publishing requires the matching version tag.")
    token = os.environ.pop("CARGO_REGISTRY_TOKEN", "")
    if not token:
        sys.exit("Set CARGO_REGISTRY_TOKEN in the crates-io environment.")
    # New names have a burst limit of five, then one every ten minutes.
    new_crates = 0
    for name, checksum, first in pending:
        if first:
            new_crates += 1
        if first and new_crates > 5:
            print("Waiting for the crates.io publish quota.", flush=True)
            time.sleep(610)
        # CI built and tested these archives. Avoid running build scripts with the token.
        options = ["--locked", "--no-verify", "-p", name]
        subprocess.run(["cargo", "package", *options], check=True)
        archive = Path("target/package", f"{name}-{version}.crate")
        if hashlib.sha256(archive.read_bytes()).hexdigest() != checksum:
            sys.exit(f"{name} differs from the archive checked by CI.")
        subprocess.run(["cargo", "publish", *options], check=True,
                       env={**os.environ, "CARGO_REGISTRY_TOKEN": token})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["version", "plan", "publish"])
    args = parser.parse_args()
    version, names = workspace()
    if args.command == "version":
        print(version)
        return
    pending = plan(version, names, Path("artifacts/crates"))
    print(f"Pending {version}:", ", ".join(name for name, _, _ in pending) or "none", flush=True)
    if args.command == "publish":
        upload(version, pending)


if __name__ == "__main__":
    main()
