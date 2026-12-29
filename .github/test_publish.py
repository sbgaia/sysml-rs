"""Exercise release guards without calling Cargo or a registry."""
from contextlib import chdir
import hashlib
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import publish

VERSION = "0.1.0"
NAME = "sysml-rs"
CHECKSUM = hashlib.sha256(b"example").hexdigest()
ENV = {"GITHUB_REF": "refs/tags/v0.1.0", "CARGO_REGISTRY_TOKEN": "example"}


class Publishing(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.enterContext(chdir(temp.name))
        self.enterContext(patch.dict(os.environ, ENV, clear=True))
        self.run_cargo = self.enterContext(patch("publish.subprocess.run"))
        self.sleep = self.enterContext(patch("publish.time.sleep"))
        self.registry = self.enterContext(patch("publish.published"))
        self.directory = Path("target/package")
        self.directory.mkdir(parents=True)
        self.archive(NAME)

    def archive(self, name):
        (self.directory / f"{name}-{VERSION}.crate").write_bytes(b"example")

    def test_skip_only_identical_live_versions(self):
        self.registry.return_value = {VERSION: {"cksum": CHECKSUM, "yanked": False}}
        self.assertEqual(publish.plan(VERSION, [NAME], self.directory), [])
        for checksum, yanked in [("changed", False), (CHECKSUM, True)]:
            self.registry.return_value = {VERSION: {"cksum": checksum, "yanked": yanked}}
            with self.assertRaises(SystemExit):
                publish.plan(VERSION, [NAME], self.directory)
        self.run_cargo.assert_not_called()

    def test_require_tag_and_token(self):
        for key in ENV:
            with patch.dict(os.environ, {key: ""}), self.assertRaises(SystemExit):
                publish.upload(VERSION, [(NAME, CHECKSUM, True)])
        self.run_cargo.assert_not_called()

    def test_changed_archive_stops_before_upload(self):
        with self.assertRaises(SystemExit):
            publish.upload(VERSION, [(NAME, "changed", True)])
        self.assertEqual(self.run_cargo.call_count, 1)
        self.assertEqual(self.run_cargo.call_args.args[0][:2], ["cargo", "package"])

    def test_first_release_pacing_and_credentials(self):
        names = [f"crate-{i}" for i in range(9)]
        for name in names:
            self.archive(name)
        self.registry.return_value = {}
        pending = publish.plan(VERSION, names, self.directory)
        self.run_cargo.assert_not_called()
        publish.upload(VERSION, pending)
        self.assertEqual(self.sleep.call_count, 4)
        self.assertEqual(self.run_cargo.call_count, 18)
        for i, call in enumerate(self.run_cargo.call_args_list):
            self.assertEqual(call.args[0][-1], names[i // 2])
            if i % 2:
                self.assertEqual(call.args[0][1], "publish")
                self.assertEqual(call.kwargs["env"]["CARGO_REGISTRY_TOKEN"], "example")
            else:
                self.assertEqual(call.args[0][1], "package")
                self.assertNotIn("env", call.kwargs)
        self.assertNotIn("CARGO_REGISTRY_TOKEN", os.environ)

    def test_existing_crates_do_not_wait(self):
        self.registry.return_value = {"0.0.1": {}}
        publish.upload(VERSION, publish.plan(VERSION, [NAME] * 6, self.directory))
        self.sleep.assert_not_called()


if __name__ == "__main__":
    unittest.main()
