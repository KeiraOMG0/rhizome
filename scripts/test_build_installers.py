#!/usr/bin/env python3
"""Host tests for scripts/build_installers.py: asset names (the same names release.py collects
and `rhizome update install` points to), the installed-by marker, the license RTF, the
Distribution.xml template, the nfpm variables and the packaging files' invariants.

Run: python scripts/test_build_installers.py
"""
import json
import pathlib
import re
import shutil
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import build_installers as bi  # noqa: E402
import release as rel  # noqa: E402

V = "9.9.9"
ROOT = bi.ROOT
SELFUPDATE = (ROOT / "crates" / "cli" / "src" / "selfupdate.rs").read_text(encoding="utf-8")


class Names(unittest.TestCase):
    def test_asset_names(self):
        self.assertEqual(bi.asset_names(V), [
            "rhizome-9.9.9-x64.msi", "rhizome-9.9.9.pkg",
            "rhizome_9.9.9_amd64.deb", "rhizome_9.9.9_arm64.deb",
            "rhizome-9.9.9.x86_64.rpm", "rhizome-9.9.9.aarch64.rpm",
            "rhizome-desktop_9.9.9_amd64.deb", "rhizome-desktop_9.9.9_arm64.deb",
            "rhizome-desktop-9.9.9.x86_64.rpm", "rhizome-desktop-9.9.9.aarch64.rpm",
        ])
        # release.yml uploads and attests dist/release/vX.Y.Z/rhizome[-_]*
        self.assertTrue(all(re.match(r"rhizome[-_]", n) for n in bi.asset_names(V)))

    def test_cli_names_the_same_files(self):
        # crates/cli/src/selfupdate.rs package_asset() formats
        for fmt in ('"rhizome_{version}_{deb}.deb"', '"rhizome-{version}.{rpm}.rpm"',
                    '"rhizome-{version}.pkg"', '"rhizome-{version}-x64.msi"'):
            self.assertIn(fmt, SELFUPDATE)

    def test_desktop_names_the_same_files(self):
        # crates/desktop/src/selfupdate.rs package_asset() formats
        desktop = (ROOT / "crates" / "desktop" / "src" / "selfupdate.rs").read_text(encoding="utf-8")
        for fmt in ('"rhizome-desktop_{version}_{deb}.deb"', '"rhizome-desktop-{version}.{rpm}.rpm"',
                    '"rhizome-{version}.pkg"', '"rhizome-{version}-x64.msi"'):
            self.assertIn(fmt, desktop)
        self.assertIn('join("share").join(PROGRAM).join("installed-by")', desktop)
        self.assertIn('join("Resources").join("installed-by")', desktop)

    def test_collect_only_requires_the_installers(self):
        tmp = pathlib.Path(tempfile.mkdtemp())
        try:
            fixed = [f"rhizome-module-v{V}.zip", f"rhizome-manager-v{V}.apk", f"rhizome-daemon-arm64-v{V}"]
            for n in fixed + [f"rhizome-cli-windows-x64-v{V}.exe"] + bi.asset_names(V)[1:]:
                (tmp / n).write_bytes(b"x")
            for p in ("linux-x86_64", "linux-aarch64", "macos-x86_64", "macos-aarch64"):
                (tmp / f"rhizome-cli-{p}-v{V}").write_bytes(b"x")
            named, _, missing = rel.scan_collect_dir(tmp, fixed + rel.installer_names(V), V)
            self.assertEqual(missing, ["rhizome-9.9.9-x64.msi"])
            self.assertIn("rhizome_9.9.9_arm64.deb", named.values())
        finally:
            shutil.rmtree(tmp)


class Contents(unittest.TestCase):
    def test_marker(self):
        for kind in ("msi", "deb", "rpm", "pkg"):
            m = bi.marker(kind)
            lines = [line for line in m.splitlines() if line and not line.startswith("#")]
            self.assertEqual(lines, [f"installer={kind}"])
        self.assertIn('strip_prefix("installer=")', SELFUPDATE)

    def test_license_rtf(self):
        rtf = bi.license_rtf("a {b} \\c\r\nd \u00e9\n")
        self.assertTrue(rtf.startswith("{\\rtf1\\ansi"))
        self.assertIn("a \\{b\\} \\\\c\\par\nd \\u233?\\par", rtf)
        self.assertTrue(rtf.isascii())
        full = bi.license_rtf((ROOT / "LICENSE").read_text(encoding="utf-8"))
        self.assertEqual(full.count("{") - full.count("\\{"), full.count("}") - full.count("\\}"))

    def test_distribution_xml(self):
        tpl = (ROOT / "packaging" / "macos" / "Distribution.xml").read_text(encoding="utf-8")
        doc = ET.fromstring(bi.distribution_xml(tpl, V).encode())
        self.assertEqual(doc.find("title").text, "Rhizome 9.9.9")
        refs = doc.findall("pkg-ref")
        self.assertTrue(any(r.get("id") == bi.PKG_ID and r.get("version") == V and r.text == "rhizome-cli.pkg" for r in refs))
        self.assertEqual([c.get("id") for c in doc.findall("choice")], ["cli"], "no desktop choice without --desktop")
        self.assertNotIn("@DESKTOP_LINE@", bi.distribution_xml(tpl, V))
        doc = ET.fromstring(bi.distribution_xml(tpl, V, desktop=True).encode())
        self.assertEqual([c.get("id") for c in doc.findall("choice")], ["cli", "desktop"])
        self.assertEqual([line.get("choice") for line in doc.find("choices-outline")], ["cli", "desktop"])
        self.assertTrue(any(r.get("id") == bi.DESKTOP_PKG_ID and r.get("version") == V and r.text == "rhizome-desktop.pkg" for r in doc.findall("pkg-ref")))
        self.assertNotEqual(doc.find("choice[@id='desktop']").get("enabled"), "false", "the desktop is optional")
        self.assertEqual(doc.find("options").get("hostArchitectures"), "arm64,x86_64")
        with self.assertRaises(ValueError):
            bi.distribution_xml("<x/>", V)

    def test_nfpm_env_covers_the_config(self):
        tmp = pathlib.Path(tempfile.mkdtemp())
        try:
            env = bi.nfpm_env(V, "aarch64", tmp / "rhizome", tmp)
            self.assertEqual(env["RHIZOME_NFPM_ARCH"], "arm64")
            self.assertEqual((tmp / "installed-by.rpm").read_text(encoding="utf-8"), bi.marker("rpm"))
            cfg = (ROOT / "packaging" / "linux" / "rhizome.nfpm.yaml").read_text(encoding="utf-8")
            used = set(re.findall(r"\$\{(\w+)\}", cfg))
            self.assertEqual(used, set(env), "every ${VAR} in the nfpm config is set, and nothing else")
            self.assertIn("dst: /usr/bin/rhizome", cfg)
            self.assertIn("dst: /usr/share/rhizome/installed-by", cfg)
            self.assertNotRegex(cfg, r"(?m)^depends:", "the static CLI depends on nothing")
            filled = bi.fill_template(cfg, env)
            self.assertNotIn("${", filled)
            self.assertIn(f"version: {V}\n", filled)
            with self.assertRaises(KeyError):
                bi.fill_template("${NOPE}", env)
        finally:
            shutil.rmtree(tmp)

    def test_nfpm_desktop_env_covers_the_config(self):
        tmp = pathlib.Path(tempfile.mkdtemp())
        try:
            env = bi.nfpm_desktop_env(V, "x86_64", tmp / "rhizome-desktop", tmp)
            cfg = (ROOT / "packaging" / "linux" / "rhizome-desktop.nfpm.yaml").read_text(encoding="utf-8")
            self.assertEqual(set(re.findall(r"\$\{(\w+)\}", cfg)), set(env))
            for k, path in env.items():
                if k.startswith(("RHIZOME_ICON", "RHIZOME_DESKTOP_ENTRY", "RHIZOME_LICENSE")):
                    self.assertTrue(pathlib.Path(path).is_file(), path)
            self.assertIn("name: rhizome-desktop", cfg)
            self.assertIn("dst: /usr/share/rhizome-desktop/installed-by", cfg)
            self.assertIn("libwebkit2gtk-4.1-0", cfg)
            self.assertIn(bi.desktop_marker("deb"), (tmp / "desktop-installed-by.deb").read_text(encoding="utf-8"))
            entry = (ROOT / "packaging" / "linux" / "dev.rhizome.desktop.desktop").read_text(encoding="utf-8")
            self.assertIn("Exec=rhizome-desktop\n", entry)
            self.assertIn("Icon=rhizome-desktop\n", entry)
        finally:
            shutil.rmtree(tmp)

    def test_app_bundle(self):
        import plistlib
        tmp = pathlib.Path(tempfile.mkdtemp())
        try:
            (tmp / "bin").write_bytes(b"\xcf\xfa\xed\xfe")
            app = bi.make_app(tmp, tmp / "bin", V, "pkg")
            info = plistlib.loads((app / "Contents" / "Info.plist").read_bytes())
            self.assertEqual((info["CFBundleExecutable"], info["CFBundleIdentifier"], info["CFBundleShortVersionString"]), ("rhizome-desktop", bi.DESKTOP_PKG_ID, V))
            self.assertTrue((app / "Contents" / "MacOS" / "rhizome-desktop").is_file())
            self.assertTrue((app / "Contents" / "Resources" / info["CFBundleIconFile"]).is_file())
            self.assertIn("installer=pkg", (app / "Contents" / "Resources" / "installed-by").read_text(encoding="utf-8"))
        finally:
            shutil.rmtree(tmp)

    def test_linux_cli_args(self):
        tmp = pathlib.Path(tempfile.mkdtemp())
        try:
            (tmp / "r").write_bytes(b"x")
            self.assertEqual(bi.parse_linux_clis([f"x86_64={tmp / 'r'}"]), {"x86_64": tmp / "r"})
            for bad in ("amd64=x", "x86_64"):
                with self.assertRaises(SystemExit):
                    bi.parse_linux_clis([bad])
        finally:
            shutil.rmtree(tmp)


class WixSource(unittest.TestCase):
    def setUp(self):
        self.text = (ROOT / "packaging" / "windows" / "rhizome.wxs").read_text(encoding="utf-8")
        self.doc = ET.fromstring(self.text.encode())
        self.ns = {"w": "http://wixtoolset.org/schemas/v4/wxs"}

    def test_per_user_and_stable_upgrade_code(self):
        pkg = self.doc.find("w:Package", self.ns)
        self.assertEqual(pkg.get("Scope"), "perUser")
        self.assertEqual(pkg.get("UpgradeCode"), "7CFA6F3B-3B94-4D31-A6BE-6FE569F5FE3A", "never change the UpgradeCode")
        self.assertIsNotNone(pkg.find("w:MajorUpgrade", self.ns))

    def test_path_entry_is_removed_on_uninstall(self):
        env = self.doc.find(".//w:Environment", self.ns)
        self.assertEqual((env.get("Name"), env.get("Part"), env.get("System"), env.get("Permanent")), ("PATH", "last", "no", "no"))
        self.assertEqual(env.get("Value"), "[BINDIR]")

    def test_components_have_hkcu_key_paths(self):
        comps = self.doc.findall(".//w:Component", self.ns)
        self.assertGreaterEqual(len(comps), 4)
        for c in comps:
            reg = c.find("w:RegistryValue", self.ns)
            self.assertIsNotNone(reg, c.get("Id"))
            self.assertEqual((reg.get("Root"), reg.get("KeyPath")), ("HKCU", "yes"), c.get("Id"))
            self.assertRegex(c.get("Guid", ""), r"^[0-9A-F]{8}(-[0-9A-F]{4}){3}-[0-9A-F]{12}$", c.get("Id"))

    def test_desktop_feature_only_with_the_app(self):
        self.assertRegex(self.text, r"<\?ifdef DesktopWxs\?>\s*<Feature Id=\"Desktop\"")

    def test_desktop_fragment(self):
        text = (ROOT / "packaging" / "windows" / "desktop.wxs").read_text(encoding="utf-8")
        doc = ET.fromstring(text.encode())
        group = doc.find(".//w:ComponentGroup", self.ns)
        self.assertEqual(group.get("Id"), "DesktopComponents")
        comps = group.findall("w:Component", self.ns)
        self.assertEqual(len(comps), 3)
        for c in comps:
            reg = c.find("w:RegistryValue", self.ns)
            self.assertEqual((reg.get("Root"), reg.get("KeyPath")), ("HKCU", "yes"), c.get("Id"))
            self.assertRegex(c.get("Guid", ""), r"^[0-9A-F]{8}(-[0-9A-F]{4}){3}-[0-9A-F]{12}$", c.get("Id"))
        main_guids = set(re.findall(r'Guid="([^"]+)"', self.text))
        self.assertFalse(main_guids & {c.get("Guid") for c in comps}, "GUIDs are unique")
        self.assertIn('Name="rhizome-desktop.exe"', text)
        self.assertIn('Directory="BINDIR"', text)
        self.assertIn("$(DesktopMarkerFile)", text)

    def test_ui_extension_matches_wix(self):
        manifest = json.loads((ROOT / ".config" / "dotnet-tools.json").read_text(encoding="utf-8"))
        self.assertEqual(bi.wix_version(), manifest["tools"]["wix"]["version"])
        self.assertTrue(bi.wix_version().startswith("5."), "WiX 5 (MS-RL); 6+ needs the OSMF EULA accepted (docs/INSTALL.md)")


class MacUninstall(unittest.TestCase):
    def test_script(self):
        s = (ROOT / "packaging" / "macos" / "rhizome-uninstall").read_bytes()
        self.assertTrue(s.startswith(b"#!/bin/sh\n"))
        self.assertNotIn(b"\r", s, "LF line endings")
        self.assertIn(b"pkgutil --forget \"$ID\"", s)
        self.assertIn(f"ID={bi.PKG_ID}".encode(), s)
        self.assertIn(f"DESKTOP_ID={bi.DESKTOP_PKG_ID}".encode(), s)
        self.assertIn(b'pkgutil --forget "$DESKTOP_ID"', s)


if __name__ == "__main__":
    unittest.main()
