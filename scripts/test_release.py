#!/usr/bin/env python3
"""Host tests for scripts/release.py and scripts/build_cli.py: CLI asset names, the tar.gz
layout (executable bit, owner, reproducibility) and the --collect-only input rules.

Run: python scripts/test_release.py
"""
import pathlib
import shutil
import sys
import tarfile
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import build_cli as bc  # noqa: E402
import release as rel  # noqa: E402

V = "9.9.9"
FIXED = [f"rhizome-module-v{V}.zip", f"rhizome-manager-v{V}.apk", f"rhizome-daemon-arm64-v{V}"]
UNIX_RAW = [f"rhizome-cli-{p}-v{V}" for p in ("linux-x86_64", "linux-aarch64", "macos-x86_64", "macos-aarch64")]


class Release(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp())

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def test_asset_names(self):
        self.assertEqual(rel.cli_asset_name("x86_64-pc-windows-msvc", V), f"rhizome-cli-windows-x64-v{V}.exe")
        self.assertEqual(rel.cli_asset_name("aarch64-unknown-linux-musl", V), f"rhizome-cli-linux-aarch64-v{V}.tar.gz")
        self.assertEqual(rel.cli_asset_name("aarch64-apple-darwin", V), f"rhizome-cli-macos-aarch64-v{V}.tar.gz")
        self.assertTrue(all(rel.cli_asset_name(t, V).startswith("rhizome-") for t in rel.CLI_TARGETS))

    def test_tar_gz_layout_and_reproducible(self):
        b = self.tmp / "rhizome"
        b.write_bytes(b"\x7fELF stand-in")
        a, c = self.tmp / "a.tar.gz", self.tmp / "c.tar.gz"
        rel.write_tar_gz(a, "top", b, 1700000000)
        rel.write_tar_gz(c, "top", b, 1700000000)
        self.assertEqual(a.read_bytes(), c.read_bytes())
        with tarfile.open(a) as t:
            m = {i.name: i for i in t.getmembers()}
            self.assertEqual(sorted(m), ["top/LICENSE", "top/rhizome"])
            self.assertEqual(m["top/rhizome"].mode, 0o755)
            self.assertEqual(m["top/LICENSE"].mode, 0o644)
            self.assertEqual((m["top/rhizome"].uid, m["top/rhizome"].uname, m["top/rhizome"].mtime), (0, "", 1700000000))
            self.assertEqual(t.extractfile("top/rhizome").read(), b"\x7fELF stand-in")

    def fill(self, names):
        for n in names:
            (self.tmp / n).write_bytes(b"x")

    def test_collect_dir_complete(self):
        self.fill(FIXED + UNIX_RAW + [f"rhizome-cli-windows-x64-v{V}.exe"])
        named, clis, missing = rel.scan_collect_dir(self.tmp, FIXED, V)
        self.assertEqual(missing, [])
        self.assertEqual(sorted(clis), ["aarch64-apple-darwin", "aarch64-unknown-linux-musl", "x86_64-apple-darwin", "x86_64-unknown-linux-musl"])
        self.assertEqual(sorted(named.values()), sorted(FIXED + [f"rhizome-cli-windows-x64-v{V}.exe"]))

    def test_collect_dir_missing_and_prepackaged(self):
        self.fill(FIXED[:2] + UNIX_RAW[1:] + [f"rhizome-cli-linux-x86_64-v{V}.tar.gz"])
        named, clis, missing = rel.scan_collect_dir(self.tmp, FIXED, V)
        self.assertIn(f"rhizome-cli-linux-x86_64-v{V}.tar.gz", named.values())
        self.assertNotIn("x86_64-unknown-linux-musl", clis)
        self.assertEqual(missing, [FIXED[2], f"rhizome-cli-windows-x64-v{V}.exe"])

    def test_collect_dir_raw_and_packaged_conflict(self):
        self.fill([UNIX_RAW[0], f"rhizome-cli-linux-x86_64-v{V}.tar.gz"])
        with self.assertRaises(SystemExit):
            rel.scan_collect_dir(self.tmp, FIXED, V)


class BuildCli(unittest.TestCase):
    def test_tool_choice(self):
        w, l, m = "x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu", "aarch64-apple-darwin"
        self.assertEqual(bc.choose_tool(w, w), "cargo")
        self.assertEqual(bc.choose_tool("x86_64-unknown-linux-musl", w), "zigbuild")
        self.assertEqual(bc.choose_tool("x86_64-unknown-linux-musl", l), "zigbuild")
        self.assertEqual(bc.choose_tool("x86_64-apple-darwin", m), "cargo")
        self.assertEqual(bc.choose_tool(m, l), "zigbuild")
        self.assertEqual(bc.exe_name(w), "rhizome.exe")
        self.assertEqual(bc.exe_name(m), "rhizome")

    def test_remap_order(self):
        f = bc.remap_flags()
        self.assertTrue(f[0].startswith(f"--remap-path-prefix={pathlib.Path.home()}="))
        self.assertTrue(f[-1].endswith("=/rhizome"), "the checkout (most specific) wins: last")


if __name__ == "__main__":
    unittest.main()
