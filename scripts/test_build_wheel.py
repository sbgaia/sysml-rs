"""Test the release helpers without compiling the project."""
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from zipfile import ZipFile

import build_wheel
import release


class BuildWheel(unittest.TestCase):
    def leaks(self, data, directories, name="sysml_rs/_native.so", **options):
        with TemporaryDirectory() as temporary:
            wheel = Path(temporary, "test.whl")
            with ZipFile(wheel, "w") as archive:
                archive.writestr(name, data)
            return release.find_leaks(wheel, directories, **options)

    def test_directories_are_ordered(self):
        with TemporaryDirectory() as temporary:
            home = Path(temporary).resolve()
            target = str(home / "target")
            outputs = [json.dumps({"target_directory": target}), f"{home / 'rust'}\n"]
            environment = {"CARGO_HOME": str(home / "cargo"), "RUSTUP_HOME": str(home / "rustup")}
            with (
                patch.object(release, "run", side_effect=outputs),
                patch.object(Path, "home", return_value=home),
                patch.dict(os.environ, environment),
            ):
                found = release.build_directories()
        paths = [path for path, _ in found]
        self.assertEqual(paths, sorted(paths, key=len))
        labels = dict(found)
        self.assertEqual(labels[str(home)], "home")
        self.assertEqual(labels[str(home / "cargo")], "cargo")
        self.assertEqual(labels[str(home / "rustup")], "rustup")
        self.assertEqual(labels[str(home / "rust")], "sysroot")
        self.assertEqual(labels[target], "target")
        self.assertEqual(labels[str(release.ROOT)], "workspace")

    def test_existing_flags_come_first(self):
        directories = [("/home/some one", "home"), ("/home/some one/.cargo", "cargo")]
        remaps = [
            "--remap-path-prefix=/home/some one=/remapped/home",
            "--remap-path-prefix=/home/some one/.cargo=/remapped/cargo",
        ]
        for environment, existing in [
            ({}, []),
            ({"RUSTFLAGS": " -C  opt-level=2 "}, ["-C", "opt-level=2"]),
            ({"CARGO_ENCODED_RUSTFLAGS": "", "RUSTFLAGS": "-g"}, []),
            ({"CARGO_ENCODED_RUSTFLAGS": "--cfg\x1fa b", "RUSTFLAGS": "-g"}, ["--cfg", "a b"]),
        ]:
            flags = release.rust_flags(environment, directories)
            self.assertEqual(flags.split("\x1f"), existing + remaps)

    def test_leaks_are_found_without_repeating_the_path(self):
        directories = [("/home/someone", "home")]
        for options in [
            {"data": b"text/home/someone/.rustup/lib.rs"},
            {"data": b"", "name": "data/home/someone/file"},
        ]:
            leak, = self.leaks(directories=directories, windows=False, **options)
            self.assertIn("home directory", leak)
            self.assertNotIn("someone", leak)
        self.assertEqual(self.leaks(b"/remapped/home/lib.rs", directories, windows=False), [])

    def test_short_directories_match_only_at_the_start(self):
        directories = [("/io", "workspace")]
        self.assertEqual(self.leaks(b"library/std/src/io/mod.rs", directories, windows=False), [])
        self.assertTrue(self.leaks(b"\0/io/engine/src/lib.rs", directories, windows=False))

    def test_windows_spellings(self):
        directories = [(r"C:\Users\Someone", "home")]
        for data in [rb"C:\Users\Someone\x", rb"c:\\users\\someone\\x", b"C:/Users/Someone/x"]:
            self.assertTrue(self.leaks(data, directories, windows=True))


class Notices(unittest.TestCase):
    def test_only_runtime_crates_and_original_text(self):
        report = {"licenses": [{
            "source_path": "LICENSE",
            "text": "Copyright Example",
            "used_by": [{"crate": {"name": name, "version": "1.0.0"}}
                        for name in ("runtime", "build")],
        }]}
        data = release.render_notices(report, {"runtime v1.0.0"})
        self.assertIn(b"runtime v1.0.0", data)
        self.assertIn(b"Copyright Example", data)
        self.assertNotIn(b"build", data)
        with self.assertRaisesRegex(SystemExit, "missing v1"):
            release.render_notices(report, {"runtime v1.0.0", "missing v1"})
        report["licenses"][0]["source_path"] = None
        with self.assertRaisesRegex(SystemExit, "original license"):
            release.render_notices(report, {"runtime v1.0.0"})

    def test_cleanup_after_interruption_and_no_overwrite(self):
        with TemporaryDirectory() as tmp, patch.object(release, "ROOT", Path(tmp)):
            files = {"LICENSE-THIRD-PARTY": b"generated", "LICENSE-RUST.html": b"rust"}
            with self.assertRaises(KeyboardInterrupt), build_wheel.stage_notices(files):
                raise KeyboardInterrupt
            self.assertEqual(list(Path(tmp).iterdir()), [])
            existing = Path(tmp, "LICENSE-RUST.html")
            existing.write_bytes(b"existing")
            with self.assertRaises(FileExistsError), build_wheel.stage_notices(files):
                self.fail("overwrote a file")
            self.assertEqual(list(Path(tmp).iterdir()), [existing])
            self.assertEqual(existing.read_bytes(), b"existing")

    def test_wheel_metadata_and_text_must_match(self):
        with TemporaryDirectory() as tmp:
            wheel = Path(tmp, "test.whl")
            with ZipFile(wheel, "w") as archive:
                archive.writestr("a.dist-info/METADATA", "License-File: LICENSE-THIRD-PARTY")
                archive.writestr("a.dist-info/licenses/LICENSE-THIRD-PARTY", b"text")
                archive.writestr("a.dist-info/licenses/LICENSE-RUST.html", b"rust")
            build_wheel.check_notices(wheel, {"LICENSE-THIRD-PARTY": b"text"})
            with self.assertRaises(SystemExit):
                build_wheel.check_notices(wheel, {"LICENSE-THIRD-PARTY": b"other"})
            with self.assertRaises(SystemExit):
                build_wheel.check_notices(wheel, {"LICENSE-RUST.html": b"rust"})


if __name__ == "__main__":
    unittest.main()
