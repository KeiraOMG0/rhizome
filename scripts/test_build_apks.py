#!/usr/bin/env python3
"""Host tests for the module bundling of scripts/build_apks.py (docs/ONBOARDING.md): the
bundled zip must have the app's version, and builds are reproducible (so the zip in the APK
is byte-identical to the released rhizome-module-v<v>.zip).

Run: python scripts/test_build_apks.py
"""
import pathlib
import shutil
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import build_apks as ba  # noqa: E402
import build_module as bm  # noqa: E402


class Bundling(unittest.TestCase):
    def test_version_must_match_the_app(self):
        ok = f"id=rhizome\nversion=v{ba.VERSION}\nversionCode={ba.VERSION_CODE}\n"
        self.assertEqual(ba.check_module_version(ok), [])
        self.assertEqual(len(ba.check_module_version(f"version={ba.VERSION}\nversionCode={ba.VERSION_CODE}\n")), 1)
        self.assertEqual(len(ba.check_module_version(f"version=v{ba.VERSION}\nversionCode=1{ba.VERSION_CODE}\n")), 1)
        self.assertEqual(len(ba.check_module_version("id=rhizome\n")), 2)

    def test_zip_module_prop_is_stamped_from_version_env(self):
        # The repo's module.prop says version=dev; the zip carries version.env's version.
        import zipfile
        tmp = pathlib.Path(tempfile.mkdtemp())
        try:
            out = tmp / "m.zip"
            bm.build_zip(out, ba.ROOT / "module", b"x", b"y")
            with zipfile.ZipFile(out) as z:
                prop = z.read("module.prop").decode("utf-8")
            self.assertEqual(ba.check_module_version(prop), [], prop)
            self.assertEqual(bm.check_zip(out), [])
        finally:
            shutil.rmtree(tmp, ignore_errors=True)

    def test_versions_come_from_version_env(self):
        import version
        v, code = version.read()
        self.assertEqual((ba.VERSION, ba.VERSION_CODE), (v, str(code)))
        self.assertEqual(version.problems(), [], "run python scripts/version.py <version>")

    def test_version_helpers(self):
        import version
        self.assertEqual(version.parse("# c\nRHIZOME_VERSION=1.2.3\nRHIZOME_VERSION_CODE=7\n"), ("1.2.3", 7))
        with self.assertRaises(ValueError):
            version.parse("RHIZOME_VERSION=1.2\nRHIZOME_VERSION_CODE=7\n")
        with self.assertRaises(ValueError):
            version.parse("RHIZOME_VERSION=1.2.3\nRHIZOME_VERSION_CODE=x\n")
        cargo = '[workspace]\nmembers = []\n\n[workspace.package]\nedition = "2021"\nversion = "0.1.0"\n\n[dependencies]\nversion = "9"\n'
        self.assertEqual(version.cargo_version(cargo), "0.1.0")
        new = version.set_cargo_version(cargo, "0.2.0")
        self.assertEqual(version.cargo_version(new), "0.2.0")
        self.assertIn('version = "9"', new)  # only the workspace version changes
        self.assertEqual(version.stamp_module_prop("id=r\nversion=dev\nversionCode=0\n", "1.2.3", 7), "id=r\nversion=v1.2.3\nversionCode=7\n")
        self.assertIn('NAME = "1.2.3"', version.java_class("1.2.3", 7))

    def test_zip_is_reproducible(self):
        tmp = pathlib.Path(tempfile.mkdtemp())
        try:
            module = tmp / "module"
            shutil.copytree(ba.ROOT / "module", module)
            (module / "manager.cert").write_text("00" * 32 + "\n", encoding="utf-8")
            a, b = tmp / "a.zip", tmp / "b.zip"
            bm.build_zip(a, module, b"\x7fELF", b"PK", "arm64", b"PK2")
            bm.build_zip(b, module, b"\x7fELF", b"PK", "arm64", b"PK2")
            self.assertEqual(a.read_bytes(), b.read_bytes())
        finally:
            shutil.rmtree(tmp)


if __name__ == "__main__":
    unittest.main()
