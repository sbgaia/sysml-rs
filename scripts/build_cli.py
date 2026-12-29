"""Package the native sysml-cli executable with its license notices."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

import release


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=Path("dist"), help="default: %(default)s")
    out = parser.parse_args().out
    files = release.notices("cli")
    directories = release.build_directories()
    env = os.environ.copy()
    env["CARGO_ENCODED_RUSTFLAGS"] = release.rust_flags(env, directories)
    messages = release.run(
        os.environ.get("CARGO", "cargo"), "build", "--locked", "--release",
        "--target", release.host(), "-p", "sysml-rs-cli", "--message-format=json-render-diagnostics",
        env=env, stdout=subprocess.PIPE,
    )
    binary, = (
        Path(item["executable"]) for item in map(json.loads, messages.splitlines())
        if item.get("executable") and item["target"]["name"] == "sysml-cli"
    )
    out.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix=".cli-", dir=out.resolve()) as temporary:
        path = Path(temporary) / f"sysml-cli-{release.host()}.zip"
        with ZipFile(path, "w", ZIP_DEFLATED) as archive:
            archive.write(binary, binary.name)
            for name in ("LICENSE-APACHE", "LICENSE-MIT"):
                archive.write(release.ROOT / name, name)
            for name, data in files.items():
                # ZipFile defaults to owner-only access for entries created from bytes.
                entry = ZipInfo(name)
                entry.external_attr = 0o100644 << 16
                archive.writestr(entry, data, compress_type=ZIP_DEFLATED)
        if leaks := release.find_leaks(path, directories):
            sys.exit("\n".join(leaks))
        path.replace(out / path.name)
    print(f"Checked and saved {path.name}.")


if __name__ == "__main__":
    main()
