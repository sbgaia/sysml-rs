"""Linux smoke test for the installed wheel and a separately built CLI."""
from contextlib import contextmanager
import ctypes
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

from sysml_rs import model


@contextmanager
def accessed(entry):
    # Watch reads so silently bypassing the cache fails.
    libc = ctypes.CDLL(None, use_errno=True)
    fd = libc.inotify_init1(os.O_CLOEXEC | os.O_NONBLOCK)
    if fd < 0:
        raise OSError(ctypes.get_errno(), "inotify_init1")
    try:
        if libc.inotify_add_watch(fd, os.fsencode(entry), 1) < 0:  # IN_ACCESS
            raise OSError(ctypes.get_errno(), "inotify_add_watch")
        yield
        assert int.from_bytes(os.read(fd, 4096)[4:8], sys.byteorder) & 1
    finally:
        os.close(fd)


@contextmanager
def reused(cache, pattern="sysml-library-*.bin"):
    entry, = cache.glob(pattern)
    before = entry.stat()
    with accessed(entry):
        yield
    after = entry.stat()
    assert (after.st_ino, after.st_ctime_ns) == (before.st_ino, before.st_ctime_ns)
    assert list(cache.glob(pattern)) == [entry]


def check(cli, root):
    cache = root / "cache"
    library = root / "supply.sysml"
    source = root / "device.sysml"
    os.environ.update(SYSML_RS_CACHE_DIR=str(cache), SYSML_LIBRARY=str(library))
    library.write_text("package Supply { part def Cell; }", encoding="utf-8")
    source.write_text("package Device { part battery : Supply::Cell; part x : Missing; }",
                      encoding="utf-8")

    subprocess.run([cli, "library", "prepare"], check=True)
    with reused(cache):
        report = model.load(source, libraries=library).report()
    error, = report.errors
    assert error.rule == "unresolved-name" and error.name == "Missing"

    subprocess.run([cli, "library", "clear"], check=True)
    assert not list(cache.glob("sysml-library-*.bin"))
    model.Library.prepare([library])
    # Force a model miss so this check exercises the library snapshot.
    source.write_bytes(source.read_bytes() + b"\n")
    with reused(cache):
        result = subprocess.run([cli, "check", "--format", "json", "--library", library, source],
                                stdout=subprocess.PIPE)
    assert result.returncode == 1
    finding, = [d for d in json.loads(result.stdout)["diagnostics"] if d["severity"] == "error"]
    assert (finding["code"], finding["line"], finding["column"]) == (
        error.rule, error.line, error.column)

    # Explicit preparation returns the same reusable object as ordinary loads.
    text = "package Device { part battery : Supply::Cell; }"
    with reused(cache):
        prepared = model.Library.prepare(threads=1)
    assert not model.parse(text, libraries=prepared).unbound_references
    with reused(cache):
        assert not model.parse(text, libraries=library).unbound_references
    with reused(cache):
        assert model.Library(library).sources[0].dropped_references == 0
    assert len(model.load(source).sources) == 1
    assert model.parse(text).unbound_references

    def command(*args):
        return subprocess.check_output(
            [sys.executable, "-I", "-m", "sysml_rs", "library", *args], text=True
        ).strip()

    assert command("status") == subprocess.check_output([cli, "library", "status"], text=True).strip()
    assert command("clear") == "cleared=1"
    assert command("prepare", library, "--workers", "2") == "Library prepared."
    assert command("clear") == "cleared=1"

    # Partial loads keep file order and all diagnostics without publishing a snapshot.
    bad = root / "bad.sysml"
    missing = root / "missing.sysml"
    bad.write_text("package Bad {", encoding="utf-8")
    inputs = [missing, library, bad]
    partial = model.Library(inputs)
    state = model.SourceState
    for libraries in (inputs, partial):
        graph = model.parse(text, libraries=libraries)
        assert [s.state for s in graph.sources] == [
            state.UNREADABLE, state.BUILT, state.REJECTED, state.BUILT
        ]
        assert [s.name for s in graph.sources[:-1]] == list(map(str, inputs))
        assert not graph.unbound_references
    for path, error in [(missing, FileNotFoundError), (bad, ValueError)]:
        try:
            model.Library.prepare([library, path])
        except error as exc:
            assert str(path) in str(exc)
        else:
            raise AssertionError(f"accepted {path}")
    assert command("status") == f"directory={cache} entries=0 bytes=0"

    # The explicit disable setting takes precedence over the old Python option.
    os.environ["SYSML_LIBRARY_CACHE"] = os.environ.pop("SYSML_RS_CACHE_DIR")
    model.Library(library)
    with reused(cache):
        model.Library(library)
    os.environ["SYSML_RS_CACHE_DIR"] = ""
    assert command("status") == "directory=disabled entries=0 bytes=0"
    assert not model.parse(text, libraries=library).unbound_references
    try:
        model.Library.prepare()
    except OSError as exc:
        assert "disabled" in str(exc)
    else:
        raise AssertionError("prepared a disabled cache")


if __name__ == "__main__":
    with TemporaryDirectory() as folder:
        check(sys.argv[1], Path(folder).resolve())
