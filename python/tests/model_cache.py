"""Linux integration test for model snapshots shared by the CLI and installed wheel."""
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from unittest.mock import patch

from sysml_rs import model

# Isolated mode leaves the directory containing the test helpers off sys.path.
sys.path.insert(0, str(Path(__file__).resolve().parent))
from shared_library import accessed, reused

SNAPSHOT = "sysml-model-*.bin"


def edit(path, old, new):
    before = path.stat()
    data = path.read_bytes()
    assert data.count(old) == 1 and len(old) == len(new)
    path.write_bytes(data.replace(old, new))
    os.utime(path, ns=(before.st_atime_ns, before.st_mtime_ns))


def check(cli, root):
    project = root / "project"
    (project / ".git").mkdir(parents=True)
    (project / "src").mkdir()
    source = project / "src" / "device.sysml"
    library = root / "supply.sysml"
    source.write_bytes(b"package Device {\r\n alias battery for Supply::Cell;\r\n}")
    library.write_bytes(b"package Supply { package Cell; }")
    cache = project / ".sysml-cache"
    private = root / "private"
    os.environ.update(SYSML_RS_CACHE_DIR=str(private), HOME=str(root))

    def command():
        result = subprocess.run(
            [cli, "check", "--format", "json", "--library", library, source], capture_output=True
        )
        assert result.returncode in (0, 1, 2) and not result.stderr, result
        return result.returncode, result.stdout

    def load():
        graph = model.load(source, libraries=library)
        return tuple(str(f) for f in graph.report().findings)

    def uncached():
        with patch.dict(os.environ, SYSML_RS_CACHE_DIR=""):
            return command(), load()

    clean, findings = uncached()
    assert clean[0] == 0 and not findings
    assert not cache.exists() and not private.exists()
    assert command() == clean
    assert (cache / ".gitignore").read_bytes() == b"*\n"
    with reused(cache, SNAPSHOT):
        assert load() == findings

    # A model edit invalidates the CLI snapshot. Python publishes its replacement.
    edit(source, b"Cell", b"Pack")
    missing, errors = uncached()
    assert missing[0] == 1 and errors
    error, = json.loads(missing[1])["diagnostics"]
    assert (error["code"], error["line"]) == ("unresolved-name", 2)
    assert load() == errors
    with reused(cache, SNAPSHOT):
        assert command() == missing

    # Library bytes are part of the same key even when size and mtime match.
    edit(library, b"Cell", b"Pack")
    assert uncached() == (clean, findings)
    assert command() == clean
    with reused(cache, SNAPSHOT):
        assert load() == findings

    # A live library reads the same snapshot, and knows nothing of later edits.
    prepared = model.Library(library)
    with reused(cache, SNAPSHOT):
        assert not model.load(source, libraries=prepared).report().findings
    edit(library, b"Pack", b"Cell")
    with reused(cache, SNAPSHOT):
        assert not model.load(source, libraries=prepared).report().findings
    edit(library, b"Cell", b"Pack")

    # A project may come with snapshots from another user. Without our private
    # digest, even an intact file must be rebuilt from the supplied sources.
    entry, = cache.glob(SNAPSHOT)
    before = entry.stat()
    os.environ["SYSML_RS_CACHE_DIR"] = str(root / "another-user")
    assert load() == findings
    assert entry.stat().st_ino != before.st_ino
    with reused(cache, SNAPSHOT):
        assert command() == clean

    data = bytearray(entry.read_bytes())
    data[-1] ^= 1
    entry.write_bytes(data)
    assert command() == clean
    assert entry.read_bytes() != data
    with reused(cache, SNAPSHOT):
        assert load() == findings

    # A checkout must not be able to redirect a cache write through a symlink.
    cache.rename(project / "previous")
    outside = root / "outside"
    outside.mkdir(mode=0o700)
    cache.symlink_to(outside, target_is_directory=True)
    assert load() == findings
    with reused(root / "another-user" / "models", SNAPSHOT):
        assert command() == clean
    assert not list(outside.iterdir())

    source.write_bytes(b"package Device {")
    rejected, issues = uncached()
    assert rejected[0] == 2 and issues
    assert command() == rejected and load() == issues


def check_edits(cli, root):
    # A model edit replaces the exact snapshot but can reuse the other file.
    project = root / "edits"
    project.mkdir()
    (project / ".project.json").write_text("{}")
    catalog = project / "catalog.sysml"
    device = project / "device.sysml"
    catalog.write_bytes(b"package Catalog { package Cell; }")
    device.write_bytes(b"package Device { alias battery for Catalog::Cell; }")
    os.environ["SYSML_RS_CACHE_DIR"] = str(root / "private-edits")
    command = [cli, "check", "--format", "json", project]
    subprocess.run(command, capture_output=True, check=True)
    archive, = (project / ".sysml-cache").glob("sysml-model-*.sources")
    edit(catalog, b"Cell", b"Pack")
    with accessed(archive):
        graph = model.load(project)
    issue, = graph.report().errors
    assert issue.rule == "unresolved-name" and issue.source.name == str(device)
    edit(device, b"Cell", b"Pack")
    with accessed(archive):
        subprocess.run(command, capture_output=True, check=True)
    with reused(project / ".sysml-cache", SNAPSHOT):
        assert not model.load(project).report().errors

    # An ambiguous root is still present in the model.
    duplicate = project / "other.sysml"
    duplicate.write_bytes(b"package Catalog {}")
    for _ in range(2):
        report = model.load(project).report()
        issue, = (f for f in report.findings if f.name == "Catalog::Pack")
        assert "ambiguous" in issue.message and not issue.needs_library
    duplicate.write_bytes(b"package Other {}")
    assert not model.load(project).report().errors


if __name__ == "__main__":
    with TemporaryDirectory() as folder:
        check(Path(sys.argv[1]).resolve(), Path(folder).resolve())
        check_edits(Path(sys.argv[1]).resolve(), Path(folder).resolve())
