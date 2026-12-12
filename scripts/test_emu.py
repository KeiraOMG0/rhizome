#!/usr/bin/env python3
"""Host tests for scripts/emu.py: the pure parts (provider table, serial guard, asset and URL
selection, digest checks, KMI parsing, patch commands, AVD config). No emulator or network.

Run: python scripts/test_emu.py
"""
import hashlib
import pathlib
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import emu  # noqa: E402


class Providers(unittest.TestCase):
    def test_table(self):
        self.assertEqual(set(emu.PROVIDERS), {"stock", "magisk", "kernelsu", "ksunext", "sukisu", "apatch"})
        ports = [p.port for p in emu.PROVIDERS.values()]
        self.assertEqual(len(ports), len(set(ports)), "each rig has its own port")
        for p in emu.PROVIDERS.values():
            self.assertTrue(p.port % 2 == 0 and 5600 <= p.port < 5700, p)
            self.assertEqual(p.avd, f"rz-{p.key}")
            self.assertEqual(emu.check_serial(p.serial), p.serial)
            if p.kind != "stock":
                self.assertTrue(p.repo and p.tag and "manager" in p.assets and p.manager_pkg, p)
            if p.kind == "ksu":
                self.assertIn("{kmi}", p.assets["ko"])
                self.assertEqual(p.assets["ksud"], "ksud-x86_64-linux-android")
        self.assertTrue(emu.PROVIDERS["apatch"].experimental)
        self.assertFalse(emu.PROVIDERS["kernelsu"].experimental)

    def test_aliases(self):
        self.assertIs(emu.get_provider("KSU"), emu.PROVIDERS["kernelsu"])
        self.assertIs(emu.get_provider("kernelsu-next"), emu.PROVIDERS["ksunext"])
        self.assertIs(emu.get_provider("SukiSU_Ultra"), emu.PROVIDERS["sukisu"])
        with self.assertRaises(SystemExit):
            emu.get_provider("supersu")

    def test_fork_row(self):
        p = emu.ksu_fork("fork", "Fork", 5650, "o/r", "v1", r"x_{kmi}\.ko", r"F\.apk", "f.pkg")
        self.assertEqual((p.kind, p.serial, p.avd), ("ksu", "emulator-5650", "rz-fork"))


class SerialGuard(unittest.TestCase):
    def test_refuses_non_emulators(self):
        for bad in ["127.0.0.1:15555", "localhost:5555", "emulator-5555", "emulator-99999", "emulator-",
                    "R5CT1234", "", "emulator-5600 ", "emulator-5600;id", "-s"]:
            with self.subTest(bad=bad), self.assertRaises(SystemExit):
                emu.check_serial(bad)

    def test_accepts_emulators(self):
        for good in ["emulator-5554", "emulator-5600", "emulator-5800"]:
            self.assertEqual(emu.check_serial(good), good)

    def test_adb_wrapper_checks_before_running(self):
        with self.assertRaises(SystemExit):
            emu.adb("127.0.0.1:15555", "shell", "id")


class Assets(unittest.TestCase):
    ASSETS = [{"name": n} for n in [
        "lkm-x86_64-android15-6.6_kernelsu.ko", "lkm-x86_64-android16-6.12_kernelsu.ko",
        "lkm-aarch64-android15-6.6_kernelsu.ko", "ksud-x86_64-linux-android", "ksud-x86_64-pc-windows-gnu.exe",
        "KernelSU_v3.3.1_32680-release.apk", "KernelSU_Next_v3.4.2_33355-release.apk",
        "KernelSU_Next_v3.4.2-spoofed_33355-release.apk", "x86_64_android15-6.6_kernelsu.ko",
        "SukiSU_Nova_v3.0.0_35000-x86_64-release.apk", "SukiSU_Nova_v3.0.0_35000-arm64-v8a-release.apk",
        "Magisk-v31.1.apk", "app-debug.apk"]]

    def pick(self, key, role, kmi=""):
        return emu.select_asset(self.ASSETS, emu.PROVIDERS[key].assets[role], kmi)["name"]

    def test_selection(self):
        self.assertEqual(self.pick("kernelsu", "ko", "android15-6.6"), "lkm-x86_64-android15-6.6_kernelsu.ko")
        self.assertEqual(self.pick("ksunext", "ko", "android15-6.6"), "x86_64_android15-6.6_kernelsu.ko")
        self.assertEqual(self.pick("kernelsu", "ksud"), "ksud-x86_64-linux-android")
        self.assertEqual(self.pick("kernelsu", "manager"), "KernelSU_v3.3.1_32680-release.apk")
        self.assertEqual(self.pick("ksunext", "manager"), "KernelSU_Next_v3.4.2_33355-release.apk")
        self.assertEqual(self.pick("sukisu", "manager"), "SukiSU_Nova_v3.0.0_35000-x86_64-release.apk")
        self.assertEqual(self.pick("magisk", "manager"), "Magisk-v31.1.apk")

    def test_missing_kmi_is_an_error(self):
        with self.assertRaises(LookupError):
            self.pick("kernelsu", "ko", "android13-5.10")

    def test_kmi_is_escaped(self):
        with self.assertRaises(LookupError):
            self.pick("kernelsu", "ko", "android15-6x6")

    def test_ambiguous_is_an_error(self):
        with self.assertRaises(LookupError):
            emu.select_asset(self.ASSETS, r".*\.apk")


class Urls(unittest.TestCase):
    def test_official_release_urls_only(self):
        ok = "https://github.com/tiann/KernelSU/releases/download/v3.3.1/ksud-x86_64-linux-android"
        emu.check_download_url(ok, "tiann/KernelSU", "v3.3.1")
        for bad in [ok.replace("https", "http"), ok.replace("github.com", "evil.example"),
                    ok.replace("tiann/KernelSU", "someone/KernelSU"), ok.replace("v3.3.1", "v3.3.0"),
                    "https://github.com/tiann/KernelSU/archive/refs/tags/v3.3.1.zip",
                    "https://github.com.evil.example/tiann/KernelSU/releases/download/v3.3.1/x"]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                emu.check_download_url(bad, "tiann/KernelSU", "v3.3.1")


class Sums(unittest.TestCase):
    def test_digest(self):
        h = "a" * 64
        self.assertEqual(emu.parse_digest("sha256:" + h), h)
        for bad in [None, "", "sha1:" + h, "sha256:" + h[:-1], "sha256:" + "G" * 64]:
            self.assertIsNone(emu.parse_digest(bad))

    def test_sums_file(self):
        text = f"{'A' * 64}  rhizome.zip\n{'b' * 64} *bin/x.ko\ngarbage line\n"
        self.assertEqual(emu.parse_sums(text), {"rhizome.zip": "a" * 64, "bin/x.ko": "b" * 64})

    def test_verify(self):
        with tempfile.TemporaryDirectory() as t:
            f = pathlib.Path(t) / "x"
            f.write_bytes(b"rhizome")
            good = hashlib.sha256(b"rhizome").hexdigest()
            self.assertEqual(emu.verify_sha256(f, good.upper()), good)
            with self.assertRaises(ValueError):
                emu.verify_sha256(f, "0" * 64)


class Kernel(unittest.TestCase):
    def test_kmi(self):
        self.assertEqual(emu.kmi_from_uname("6.6.66-android15-8-gd0c43a640eab-ab13812146\n"), "android15-6.6")
        self.assertEqual(emu.kmi_from_uname("5.10.198-android12-9-00085-g226a9632f13d-ab11136126"), "android12-5.10")
        self.assertEqual(emu.kmi_from_uname("6.12.23-android16-5-g1234"), "android16-6.12")
        for bad in ["6.6.66", "5.15.104-windows-subsystem-for-android", ""]:
            with self.assertRaises(ValueError):
                emu.kmi_from_uname(bad)

    def test_ksu_patch_command(self):
        c = emu.ksu_patch_command("android15-6.6")
        for part in ["boot-patch --ramdisk", "--kmi android15-6.6", "--allow-shell", "-m /data/local/tmp/rz-emu/kernelsu.ko",
                     "--out-name ramdisk.patched.img", "RZ_PATCH_OK"]:
            self.assertIn(part, c)
        with self.assertRaises(ValueError):
            emu.ksu_patch_command("android15-6.6; reboot")

    def test_magisk_patch_script(self):
        s = emu.magisk_patch_script("/data/local/tmp/rz-emu/ramdisk.img", "/data/local/tmp/rz-emu/out.img")
        # the same cpio steps as Magisk's scripts/avd_patch.sh
        for part in ["magiskboot decompress", '"add 0750 init magiskinit"', '"patch"', '"backup ramdisk.cpio.orig"',
                     "compress=gzip ramdisk.cpio /data/local/tmp/rz-emu/out.img", "PREINITDEVICE="]:
            self.assertIn(part, s)
        self.assertNotIn("\r", s)


class EmulatorConfig(unittest.TestCase):
    def test_args(self):
        p = emu.PROVIDERS["magisk"]
        a = emu.emulator_args(p, pathlib.Path("r.img"), window=False)
        self.assertEqual(a[a.index("-memory") + 1], "2048")
        self.assertEqual(a[a.index("-cores") + 1], "2")
        self.assertEqual(a[a.index("-port") + 1], "5602")
        self.assertIn("-no-window", a)
        self.assertIn("-no-snapshot", a)
        self.assertEqual(a[a.index("-ramdisk") + 1], "r.img")
        self.assertIn("-SystemAsRoot", a)
        b = emu.emulator_args(emu.PROVIDERS["kernelsu"], pathlib.Path("r.img"), window=True)
        self.assertNotIn("-no-window", b)
        self.assertNotIn("-feature", b)

    def test_avd_config(self):
        c = emu.avd_config(emu.PROVIDERS["kernelsu"], "system-images/android-36/google_apis/x86_64/")
        rows = dict(line.split("=", 1) for line in c.splitlines())
        self.assertEqual(rows["image.sysdir.1"], "system-images/android-36/google_apis/x86_64/")
        self.assertEqual(rows["hw.ramSize"], "2048M")
        self.assertEqual(rows["hw.cpu.ncore"], "2")
        self.assertEqual(rows["PlayStore.enabled"], "no")
        self.assertEqual(rows["avd.name"], "rz-kernelsu")


class RootCheck(unittest.TestCase):
    def test_parse_id(self):
        self.assertEqual(emu.parse_id("uid=0(root) gid=0(root) groups=0(root) context=u:r:magisk:s0\n"),
                         {"uid": "0", "context": "u:r:magisk:s0"})
        self.assertEqual(emu.parse_id("su: invalid uid/gid '-c'"), {})

    def test_debug_su_is_not_provider_root(self):
        # the userdebug image's /system/xbin/su runs as u:r:su:s0: never counted for KernelSU/Magisk
        self.assertNotIn("u:r:su:s0", emu.PROVIDER_DOMAINS["ksu"])
        self.assertNotIn("u:r:su:s0", emu.PROVIDER_DOMAINS["magisk"])


if __name__ == "__main__":
    unittest.main()
