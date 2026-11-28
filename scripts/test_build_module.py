#!/usr/bin/env python3
"""Host tests for scripts/build_module.py: the zip layout that KernelSU, Magisk and APatch
need, built from the real module/ directory with stand-in binaries (no NDK build needed).

Run: python scripts/test_build_module.py
"""
import pathlib
import shutil
import sys
import tempfile
import unittest
import zipfile

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import build_module as bm  # noqa: E402


class ModuleZip(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp())
        self.zip = self.tmp / "m.zip"

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def build(self, module=bm.MODULE):
        bm.build_zip(self.zip, module, b"\x7fELF stand-in", b"PK stand-in")
        return zipfile.ZipFile(self.zip)

    def copy_module(self):
        dst = self.tmp / "module"
        shutil.copytree(bm.MODULE, dst)
        return dst

    def test_real_module_layout_is_valid(self):
        with self.build() as z:
            names = set(z.namelist())
        self.assertEqual(bm.check_zip(self.zip), [])
        for n in bm.REQUIRED:
            self.assertIn(n, names)
        # Module files sit at the zip root (no wrapping folder), as all three installers expect.
        self.assertIn("module.prop", names)
        self.assertFalse(any(n.startswith("module/") for n in names))

    def test_modes_and_line_endings(self):
        mod = self.copy_module()
        # A CRLF checkout must still produce LF scripts.
        p = mod / "service.sh"
        p.write_bytes(p.read_bytes().replace(b"\n", b"\r\n"))
        with self.build(mod) as z:
            self.assertNotIn(b"\r", z.read("service.sh"))
            mode = lambda n: (z.getinfo(n).external_attr >> 16) & 0o777  # noqa: E731
            self.assertEqual(mode("service.sh"), 0o755)
            self.assertEqual(mode(bm.INSTALLER), 0o755)
            self.assertEqual(mode("bin/rhizome-daemon"), 0o755)
            self.assertEqual(mode("sepolicy.rule"), 0o644)
            self.assertEqual(mode("bin/helper.jar"), 0o644)
            self.assertEqual(z.read(bm.UPDATER).strip(), b"#MAGISK")
        self.assertEqual(bm.check_zip(self.zip), [])

    def test_missing_installer_is_reported(self):
        mod = self.copy_module()
        shutil.rmtree(mod / "META-INF")
        self.build(mod).close()
        problems = bm.check_zip(self.zip)
        self.assertIn(f"missing {bm.INSTALLER}", problems)
        self.assertIn(f"missing {bm.UPDATER}", problems)

    def test_boot_affecting_files_are_rejected(self):
        mod = self.copy_module()
        (mod / "post-fs-data.sh").write_text("#!/system/bin/sh\n", encoding="utf-8", newline="\n")
        (mod / "system").mkdir()
        (mod / "system" / "x").write_text("x", encoding="utf-8")
        self.build(mod).close()
        problems = bm.check_zip(self.zip)
        self.assertIn("boot-affecting file post-fs-data.sh must not be shipped", problems)
        self.assertIn("boot-affecting file system/x must not be shipped", problems)

    def test_sepolicy_rule_is_allow_only(self):
        mod = self.copy_module()
        with open(mod / "sepolicy.rule", "a", encoding="utf-8", newline="\n") as f:
            f.write("permissive untrusted_app\n")
        self.build(mod).close()
        self.assertTrue(any("only allow statements" in p for p in bm.check_zip(self.zip)))

    def test_module_prop_strict_format(self):
        self.assertEqual(bm.check_prop("id=rhizome\nname=R\nversion=v1\nversionCode=8\nauthor=a\ndescription=d\n"), [])
        problems = bm.check_prop("id=1bad\nname=R\nversion=v1\nversionCode=x\nauthor=a\n")
        self.assertIn("module.prop: invalid id '1bad'", problems)
        self.assertIn("module.prop: versionCode must be an integer", problems)
        self.assertIn("module.prop: missing description", problems)

    def test_customize_removes_rule_on_kernelsu(self):
        text = (bm.MODULE / "customize.sh").read_text(encoding="utf-8")
        self.assertIn('if [ "$KSU" = true ]; then', text)
        self.assertIn('rm -f "$MODPATH/sepolicy.rule"', text)


if __name__ == "__main__":
    unittest.main()
