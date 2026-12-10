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

    def test_repo_module_prop_matches(self):
        prop = (ba.ROOT / "module" / "module.prop").read_text(encoding="utf-8")
        self.assertEqual(ba.check_module_version(prop), [], "bump module/module.prop with build_apks.VERSION")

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
