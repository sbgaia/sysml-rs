"""Build a release wheel that does not name the directories of this computer.

Run `python scripts/build_wheel.py --out dist` from the repository root. It needs
Rust, cargo-about and maturin. The wheel is for the Python that runs this script.
"""
import argparse
from contextlib import ExitStack, contextmanager
from importlib.util import find_spec
import os
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
from zipfile import ZipFile

import release


@contextmanager
def stage_notices(files):
    """Let maturin include the license files in METADATA and RECORD."""
    with ExitStack() as cleanup:
        for name, data in files.items():
            path = release.ROOT / name
            with path.open("xb") as stream:
                cleanup.callback(path.unlink)
                stream.write(data)
        yield


def check_notices(wheel, files):
    with ZipFile(wheel) as archive:
        metadata, = (name for name in archive.namelist() if name.endswith(".dist-info/METADATA"))
        headers = archive.read(metadata).splitlines()
        for name, data in files.items():
            path = metadata.removesuffix("METADATA") + "licenses/" + name
            if (f"License-File: {name}".encode() not in headers or archive.read(path) != data):
                sys.exit(f"Missing or changed {name} in the wheel.")


def main():
    parser = argparse.ArgumentParser(description="Build a release wheel without local paths.")
    parser.add_argument("--out", type=Path, default=Path("dist"), help="default: %(default)s")
    out = parser.parse_args().out

    files = release.notices("python")
    directories = release.build_directories()
    environment = os.environ.copy()
    environment["CARGO_ENCODED_RUSTFLAGS"] = release.rust_flags(environment, directories)
    maturin = [sys.executable, "-m", "maturin"] if find_spec("maturin") else ["maturin"]

    out.mkdir(parents=True, exist_ok=True)
    # The wheel reaches the output directory only after the check.
    with TemporaryDirectory(prefix=".wheel-", dir=out.resolve()) as temporary:
        with stage_notices(files):
            release.run(
                *maturin, "build", "--release", "--locked", "--target", release.host(),
                "-i", sys.executable, "--out", temporary, env=environment,
            )
        wheel, = Path(temporary).glob("*.whl")
        check_notices(wheel, files)
        if leaks := release.find_leaks(wheel, directories):
            sys.exit("\n".join(["The wheel was discarded because it names local directories.", *leaks]))
        wheel.replace(out / wheel.name)
    print(f"Checked {wheel.name} for local paths and saved it in the output directory.")


if __name__ == "__main__":
    main()
