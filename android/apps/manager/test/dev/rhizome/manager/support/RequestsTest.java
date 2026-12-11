package dev.rhizome.manager.support;

import java.util.Arrays;

import dev.rhizome.proto.Protocol.FsChownRequest;
import dev.rhizome.proto.Protocol.FsMkdirRequest;
import dev.rhizome.proto.Protocol.FsPushRequest;

/**
 * Host test (plain java, run by scripts/build_apks.py): the manager builds the same requests as
 * the CLI for modes, chown specs, mkdir / push with -p and --mode, app-grantable capabilities,
 * package names, --user, versions and the Perfetto buffer (docs/MANAGER_PARITY_CORE.md).
 */
public final class RequestsTest {
    private static int checks;

    private static void check(boolean ok, String what) {
        checks++;
        if (!ok) throw new AssertionError(what);
    }

    private static void eq(Object want, Object got, String what) {
        checks++;
        if (want == null ? got != null : !want.equals(got)) throw new AssertionError(what + "\n  want: " + want + "\n  got:  " + got);
    }

    private static void refused(Runnable r, String what) {
        checks++;
        try {
            r.run();
        } catch (IllegalArgumentException expected) {
            return;
        }
        throw new AssertionError("not refused: " + what);
    }

    public static void main(String[] args) {
        // modes: the CLI's parse_mode
        eq(0644, Requests.parseMode("0644"), "0644");
        eq(0755, Requests.parseMode("755"), "755");
        eq(07, Requests.parseMode("7"), "7");
        eq(01777, Requests.parseMode("1777"), "sticky allowed");
        eq(0600, Requests.parseMode("0o600"), "0o prefix");
        eq(null, Requests.parseMode("4755"), "setuid refused");
        eq(null, Requests.parseMode("2755"), "setgid refused");
        eq(null, Requests.parseMode("0888"), "not octal");
        eq(null, Requests.parseMode("12345"), "too long");
        eq(null, Requests.parseMode(""), "empty");
        eq(null, Requests.optionalMode("  "), "optional empty = default");
        eq(0700, Requests.optionalMode("0700"), "optional");
        refused(() -> Requests.optionalMode("6755"), "optional setuid");

        // fs.mkdir: -p when the name has several parts, --mode
        FsMkdirRequest m = Requests.mkdir("/data/local/tmp", "new", null);
        eq("/data/local/tmp/new", m.getPath(), "mkdir path");
        check(!m.getParents() && m.getMode() == 0, "mkdir: no -p, default mode");
        m = Requests.mkdir("/", "a/b/c/", 0700);
        eq("/a/b/c", m.getPath(), "mkdir nested at /");
        check(m.getParents() && m.getMode() == 0700, "mkdir -p --mode");
        for (String bad : new String[]{"", " ", "/abs", "a//b", "..", "a/../b", "./x"}) refused(() -> Requests.mkdir("/x", bad, null), "mkdir " + bad);

        // fs.push: --force, --mode, -p
        FsPushRequest p = Requests.push("/sdcard/Download", "f.bin", 12, true, 0640);
        eq("/sdcard/Download/f.bin", p.getPath(), "push path");
        check(p.getOverwrite() && p.getMode() == 0640 && !p.getMakeParents() && p.getSize() == 12, "push flags");
        p = Requests.push("/data/local/tmp/", "d/e.txt", 0, false, null);
        eq("/data/local/tmp/d/e.txt", p.getPath(), "push nested");
        check(p.getMakeParents() && p.getMode() == 0 && !p.getOverwrite(), "push -p");
        eq("/x/a", Requests.push("/x", "a/", 0, false, null).getPath(), "push: a trailing slash is dropped");

        // chown: the CLI's chown_request
        FsChownRequest c = Requests.chown("/f", "1000:1000");
        check(c.getSetUid() && c.getUid() == 1000 && c.getSetGid() && c.getGid() == 1000, "chown 1000:1000");
        c = Requests.chown("/f", "system:media_rw");
        check(!c.getSetUid() && c.getUser().equals("system") && c.getGroup().equals("media_rw"), "chown names");
        c = Requests.chown("/f", ":2000");
        check(!c.getSetUid() && c.getUser().isEmpty() && c.getSetGid() && c.getGid() == 2000, "chown :group");
        c = Requests.chown("/f", "shell:");
        check(c.getUser().equals("shell") && c.getGroup().equals("shell"), "chown user: = user's group");
        c = Requests.chown("/f", "com.example.app");
        check(c.getUser().equals("com.example.app") && c.getGroup().isEmpty() && !c.getSetGid(), "chown package");
        for (String bad : new String[]{"", ":", "a:b:c", "4294967295", "u$er", "a b"}) refused(() -> Requests.chown("/f", bad), "chown " + bad);

        // app grants: capability.rs is_app_grantable
        for (String ok : Arrays.asList("device.read", "packages.read", "packages.manage", "files.write", "backup", "network", "mod.dev.rhizome.example")) {
            check(Requests.appGrantable(ok), ok + " is grantable");
        }
        for (String no : Arrays.asList("grants.manage", "shizuku", "rescue", "terminal", "terminal.root", "settings.advanced")) {
            check(!Requests.appGrantable(no), no + " is never granted to an app");
        }

        // package names: capability.rs is_package_name
        for (String ok : Arrays.asList("com.example.app", "a.b", "com.Example_1.app", "_x.y")) check(Requests.isPackageName(ok), ok);
        for (String no : Arrays.asList("", "single", "com..x", "com.1x", "com.x.", ".com.x", "com.x-y", "com.x y")) check(!Requests.isPackageName(no), no);

        eq("", Requests.userFlag(0), "user 0");
        eq(" --user 10", Requests.userFlag(10), "user 10");
        check(Requests.sameVersion("v0.12.0", "0.12.0") && Requests.sameVersion("0.12.0", "0.12.0"), "versions");
        check(!Requests.sameVersion("0.12.0", "0.13.0"), "different versions");
        eq(0, Requests.bufferKb(0), "default buffer");
        eq(65536, Requests.bufferKb(64), "64 MiB");
        refused(() -> Requests.bufferKb(257), "buffer cap");
        for (int mb : Requests.BUFFER_MB) Requests.bufferKb(mb);

        // UNSUPPORTED_OPERATION: unknown operation (older module) vs. a source declining a topic
        check(Requests.unknownOperation("this daemon does not implement the operation"), "unknown op");
        check(Requests.unknownOperation("this daemon has no diagnostics backend"), "no backend");
        check(Requests.unknownOperation(""), "empty reason = older daemon");
        check(!Requests.unknownOperation("display information is not available from sysfs"), "source declined");
        check(!Requests.unknownOperation("dumpsys does not serve this topic"), "source declined 2");

        System.out.println("RequestsTest: " + checks + " checks ok");
    }
}
