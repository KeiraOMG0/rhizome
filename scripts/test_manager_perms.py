#!/usr/bin/env python3
"""Host tests for the manager's Android permissions and its Rhizome capability requests
(docs/MANAGER.md "Android permissions and the prompts"):

- the manifest asks for exactly the permissions the docs justify, none of the ones the audit
  ruled out, and its components keep their guards (prompts not exported, providers guarded);
- every permission the manifest asks for is listed in docs/MANAGER.md, and the docs name the
  targetSdk the build uses (a targetSdk bump must revisit that section);
- every `need(c, "<capability>", "<operation>", ...)` in the manager names the capability the
  daemon's registry requires for that operation (crates/core/src/registry.rs);
- what every manager session asks for (Daemon.CAPS) holds no dangerous capability besides
  grants.manage, and Daemon.DANGEROUS lists only dangerous ones.

Run: python scripts/test_manager_perms.py (or python -m unittest scripts/test_*.py)
"""
import pathlib
import re
import sys
import unittest
import xml.etree.ElementTree as ET

ROOT = pathlib.Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "android" / "apps" / "manager" / "AndroidManifest.xml"
MANAGER_SRC = ROOT / "android" / "apps" / "manager" / "src" / "dev" / "rhizome" / "manager"
MANAGER_MD = ROOT / "docs" / "MANAGER.md"
REGISTRY = ROOT / "crates" / "core" / "src" / "registry.rs"
CAPABILITY = ROOT / "crates" / "core" / "src" / "capability.rs"
A = "{http://schemas.android.com/apk/res/android}"

# What the manager asks for, and why (docs/MANAGER.md has the same table).
EXPECTED = {
    "android.permission.INTERNET",              # store + update check (HTTPS in the manager)
    "android.permission.ACCESS_NETWORK_STATE",  # blocked-network check (NetAccess)
    "android.permission.QUERY_ALL_PACKAGES",    # labels / icons of any app (prompts, lists)
    "moe.shizuku.manager.permission.API_V23",   # no-root mode: client of the Shizuku app
}
# Ruled out by the audit: nothing in the manager needs them (see docs/MANAGER.md).
FORBIDDEN = {
    "android.permission.SYSTEM_ALERT_WINDOW",       # the prompts are activities started by root `am start`
    "android.permission.POST_NOTIFICATIONS",        # the manager posts no notification
    "android.permission.REQUEST_INSTALL_PACKAGES",  # installs go through the daemon (apps.install)
    "android.permission.READ_EXTERNAL_STORAGE",     # files: Storage Access Framework / the daemon
    "android.permission.WRITE_EXTERNAL_STORAGE",
    "android.permission.MANAGE_EXTERNAL_STORAGE",
    "android.permission.READ_MEDIA_IMAGES",
    "android.permission.READ_MEDIA_VIDEO",
    "android.permission.READ_MEDIA_AUDIO",
    "android.permission.FOREGROUND_SERVICE",        # no service at all
    "android.permission.USE_BIOMETRIC",             # advanced mode: KeyguardManager credential intent
    "android.permission.USE_FINGERPRINT",
    "android.permission.SCHEDULE_EXACT_ALARM",
    "android.permission.USE_EXACT_ALARM",
    "android.permission.RECEIVE_BOOT_COMPLETED",    # the module starts the daemon, not the app
    "android.permission.WAKE_LOCK",
    "android.permission.READ_LOGS",
    "android.permission.WRITE_SECURE_SETTINGS",
    "android.permission.INTERACT_ACROSS_USERS",
    "android.permission.INTERACT_ACROSS_USERS_FULL",
}


def manifest():
    return ET.parse(MANIFEST).getroot()


def capability_names():
    """Capability::X -> "x.y" from capability.rs CORE, and the set of dangerous core names."""
    src = CAPABILITY.read_text(encoding="utf-8")
    names = dict(re.findall(r"\(Capability::(\w+), \"([a-z.]+)\"\)", src))
    body = re.search(r"fn is_dangerous\(&self\) -> bool \{(.*?)\n    \}", src, re.S).group(1)
    dangerous = {names[v] for v in re.findall(r"Capability::(\w+)", body) if v in names}
    return names, dangerous


def registry_caps():
    """Operation name -> capability name (None for capability-free operations)."""
    names, _ = capability_names()
    out = {}
    for op, cap in re.findall(r"\(\s*\"([a-z_.]+)\",\s*(None|Some\(C::\w+\))", REGISTRY.read_text(encoding="utf-8")):
        out[op] = None if cap == "None" else names[cap[len("Some(C::"):-1]]
    return out


def java_list(src, name):
    m = re.search(r"static final List<String> " + name + r" = .*?asList\((.*?)\)\);", src, re.S)
    return re.findall(r"\"([a-z.]+)\"", m.group(1))


class Manifest(unittest.TestCase):
    def test_permissions_are_exactly_the_justified_ones(self):
        got = {e.get(A + "name") for e in manifest().iter("uses-permission")}
        self.assertEqual(got, EXPECTED, "a permission was added or removed: update EXPECTED and docs/MANAGER.md")
        self.assertFalse(got & FORBIDDEN)
        self.assertEqual(list(manifest().iter("uses-permission-sdk-23")), [])

    def test_components_keep_their_guards(self):
        app = manifest().find("application")
        self.assertEqual(app.get(A + "allowBackup"), "false")
        # No service and no receiver: nothing that would need a foreground-service type
        # (targetSdk 34) or a runtime receiver export flag.
        self.assertEqual(app.findall("service"), [])
        self.assertEqual(app.findall("receiver"), [])
        acts = {a.get(A + "name"): a for a in app.findall("activity")}
        self.assertEqual(acts[".MainActivity"].get(A + "exported"), "true")
        for prompt in (".GrantPromptActivity", ".ShizukuPromptActivity"):
            self.assertEqual(acts[prompt].get(A + "exported"), "false", prompt + ": only the root daemon may start it")
        providers = {p.get(A + "name"): p for p in app.findall("provider")}
        self.assertEqual(providers[".ShareProvider"].get(A + "exported"), "false")
        self.assertEqual(providers[".ShareProvider"].get(A + "grantUriPermissions"), "true")
        nr = providers[".NoRootProvider"]
        self.assertEqual(nr.get(A + "exported"), "true")
        self.assertEqual(nr.get(A + "permission"), "android.permission.INTERACT_ACROSS_USERS_FULL",
                         "the Shizuku binder provider must stay guarded by a permission shell holds and apps do not")

    def test_docs_list_every_permission_and_the_target_sdk(self):
        md = MANAGER_MD.read_text(encoding="utf-8")
        section = md.split("## Android permissions and the prompts", 1)
        self.assertEqual(len(section), 2, "docs/MANAGER.md lost its permissions section")
        for p in EXPECTED:
            self.assertIn("`" + p.rsplit(".", 1)[-1] + "`", section[1], p)
        sys.path.insert(0, str(ROOT / "scripts"))
        import build_apks  # noqa: E402
        self.assertIn(f"targetSdk {build_apks.TARGET_SDK}", section[1],
                      "the targetSdk changed: revisit the permissions section (what changes at each level)")


# Checks on top of the registry's: turning a dangerous daemon setting on needs settings.advanced
# besides grants.manage (android/daemon/src/settings.rs; docs/SETTINGS.md).
EXTRA_NEEDS = {("settings.advanced", "settings.set")}


class CapabilityRequests(unittest.TestCase):
    def test_need_names_the_capability_the_registry_requires(self):
        reg = registry_caps()
        self.assertGreater(len(reg), 60)
        checked = 0
        for f in sorted(MANAGER_SRC.rglob("*.java")):
            src = f.read_text(encoding="utf-8")
            for cap, op in re.findall(r"need\(c, \"([a-z.]+)\", \"([a-z_.]+)\"", src):
                checked += 1
                if (cap, op) in EXTRA_NEEDS:
                    continue
                self.assertIn(op, reg, f"{f.name}: need(...) for unknown operation {op}")
                self.assertEqual(reg[op], cap, f"{f.name}: {op} needs {reg[op]}, the manager checks {cap}")
        self.assertGreaterEqual(checked, 25)

    def test_session_capabilities(self):
        _, dangerous = capability_names()
        src = (MANAGER_SRC / "Daemon.java").read_text(encoding="utf-8")
        caps, extra = java_list(src, "CAPS"), java_list(src, "DANGEROUS")
        # grants.manage is dangerous but the daemon gives it to the genuine manager (its cert).
        self.assertEqual([c for c in caps if c in dangerous], ["grants.manage"])
        for c in extra:
            self.assertIn(c, dangerous, f"Daemon.DANGEROUS lists {c}, which is not dangerous")
        self.assertFalse(set(caps) & set(extra))


if __name__ == "__main__":
    unittest.main()
