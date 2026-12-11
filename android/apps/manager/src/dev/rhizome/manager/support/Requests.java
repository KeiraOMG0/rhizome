package dev.rhizome.manager.support;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashSet;
import java.util.List;
import java.util.Set;

import dev.rhizome.proto.Protocol.FsChownRequest;
import dev.rhizome.proto.Protocol.FsMkdirRequest;
import dev.rhizome.proto.Protocol.FsPushRequest;

/**
 * Request rules the manager shares with the CLI, as pure Java (no Android classes) so the host
 * tests (support/RequestsTest, run by scripts/build_apks.py) can check them: octal modes like
 * the CLI's parse_mode, chown owner specs like its chown_request, fs.mkdir / fs.push requests
 * with the CLI's -p / --mode, which capabilities an app may be granted (capability.rs
 * is_app_grantable), {@code --user N}, the version comparison and the Perfetto buffer size.
 * Every rule here is also enforced by the daemon; these only let the manager refuse early with
 * the same words.
 */
public final class Requests {
    private Requests() {}

    /** Same rules as the CLI's parse_mode: 1-4 octal digits ("0o" prefix allowed), no setuid/setgid. */
    public static Integer parseMode(String s) {
        String d = s.trim();
        if (d.startsWith("0o")) d = d.substring(2);
        if (d.isEmpty() || d.length() > 4) return null;
        for (char ch : d.toCharArray()) if (ch < '0' || ch > '7') return null;
        int m = Integer.parseInt(d, 8);
        return (m & 06000) != 0 ? null : m;
    }

    /**
     * An optional mode field: empty = null (the daemon's default), otherwise {@link #parseMode}.
     * Throws IllegalArgumentException with the reason.
     */
    public static Integer optionalMode(String s) {
        if (s == null || s.trim().isEmpty()) return null;
        Integer m = parseMode(s);
        if (m == null) throw new IllegalArgumentException("“" + s.trim() + "” is not an octal mode like 0644 (setuid/setgid refused)");
        return m;
    }

    /** {@code dir}/{@code name} without doubling the slash. */
    public static String join(String dir, String name) {
        return dir.endsWith("/") ? dir + name : dir + "/" + name;
    }

    /**
     * The relative path typed for a new folder or upload: "name" or "a/b/name" (then missing
     * parents are created, like -p). No empty, "." or ".." parts, no leading "/".
     */
    static List<String> parts(String rel, String what) {
        String r = rel.trim();
        if (r.isEmpty()) throw new IllegalArgumentException("Give a " + what + " name");
        if (r.startsWith("/")) throw new IllegalArgumentException("Give a name relative to this folder (no leading “/”)");
        if (r.endsWith("/")) r = r.substring(0, r.length() - 1);
        List<String> l = new ArrayList<>(Arrays.asList(r.split("/", -1)));
        for (String p : l) {
            if (p.isEmpty() || p.equals(".") || p.equals("..")) throw new IllegalArgumentException("“" + rel.trim() + "”: no empty, “.” or “..” parts");
            if (p.indexOf('\0') >= 0) throw new IllegalArgumentException("NUL in the name");
        }
        return l;
    }

    /** fs.mkdir for {@code rel} inside {@code dir}: parents when it has several parts (rhizome fs mkdir -p). */
    public static FsMkdirRequest mkdir(String dir, String rel, Integer mode) {
        List<String> p = parts(rel, "folder");
        FsMkdirRequest.Builder b = FsMkdirRequest.newBuilder().setPath(join(dir, String.join("/", p))).setParents(p.size() > 1);
        if (mode != null) b.setMode(mode);
        return b.build();
    }

    /** fs.push of {@code size} bytes to {@code rel} inside {@code dir} (rhizome fs push [--force] [--mode] [-p]). */
    public static FsPushRequest push(String dir, String rel, long size, boolean overwrite, Integer mode) {
        List<String> p = parts(rel, "file");
        FsPushRequest.Builder b = FsPushRequest.newBuilder().setPath(join(dir, String.join("/", p))).setSize(size)
                .setOverwrite(overwrite).setMakeParents(p.size() > 1);
        if (mode != null) b.setMode(mode);
        return b.build();
    }

    /**
     * Builds an fs.chown request from {@code user}, {@code user:group}, {@code :group} or
     * {@code user:} (group = the user, as on Android), like the CLI's chown_request: numbers go
     * to uid/gid, names to user/group for the daemon to resolve. Throws IllegalArgumentException
     * with the reason.
     */
    public static FsChownRequest chown(String path, String spec) {
        FsChownRequest.Builder b = FsChownRequest.newBuilder().setPath(path);
        String s = spec.trim();
        String user;
        String group;
        int colon = s.indexOf(':');
        if (colon < 0) {
            user = s;
            group = null;
        } else {
            user = s.substring(0, colon);
            group = s.substring(colon + 1);
            if (group.contains(":")) throw new IllegalArgumentException("“" + s + "”: at most one “:” (user:group)");
            if (group.isEmpty()) group = user;
        }
        if (!user.isEmpty()) chownPart(b, user, false);
        if (group != null) {
            if (group.isEmpty()) throw new IllegalArgumentException("“" + s + "”: give a user and/or a group");
            chownPart(b, group, true);
        } else if (user.isEmpty()) {
            throw new IllegalArgumentException("Give a user and/or a group, e.g. 1000:1000");
        }
        return b.build();
    }

    private static void chownPart(FsChownRequest.Builder b, String part, boolean group) {
        boolean valid = !part.isEmpty() && part.length() <= 255;
        for (char ch : part.toCharArray()) {
            valid &= (ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') || (ch >= '0' && ch <= '9') || ch == '_' || ch == '-' || ch == '.';
        }
        if (!valid) throw new IllegalArgumentException("“" + part + "” is not a user/group id or name");
        long n = -1;
        if (part.chars().allMatch(Character::isDigit) && part.length() <= 10) n = Long.parseLong(part);
        if (n == 0xFFFFFFFFL) throw new IllegalArgumentException("4294967295 (-1) is not a valid id");
        if (n >= 0 && n < 0xFFFFFFFFL) {
            if (group) b.setGid((int) n).setSetGid(true);
            else b.setUid((int) n).setSetUid(true);
        } else if (group) {
            b.setGroup(part);
        } else {
            b.setUser(part);
        }
    }

    /** Capabilities never granted to an app (crates/core capability.rs is_app_grantable). */
    private static final Set<String> NOT_FOR_APPS = new HashSet<>(Arrays.asList(
            "grants.manage", "shizuku", "rescue", "terminal", "terminal.root", "settings.advanced"));

    /** Whether the daemon lets grants.set / grants.decide give {@code cap} to an app. */
    public static boolean appGrantable(String cap) {
        return !NOT_FOR_APPS.contains(cap); // module capabilities (mod.<pkg>) are grantable
    }

    /** A package name as the daemon accepts it (capability.rs is_package_name): two or more parts. */
    public static boolean isPackageName(String s) {
        if (s.length() > 255) return false;
        String[] parts = s.split("\\.", -1);
        if (parts.length < 2) return false;
        for (String p : parts) {
            if (p.isEmpty()) return false;
            char f = p.charAt(0);
            if (!((f >= 'a' && f <= 'z') || (f >= 'A' && f <= 'Z') || f == '_')) return false;
            for (char ch : p.toCharArray()) {
                if (!((ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') || (ch >= '0' && ch <= '9') || ch == '_')) return false;
            }
        }
        return true;
    }

    /**
     * Whether an UNSUPPORTED_OPERATION reason means "this daemon does not have the operation"
     * (session.rs: "this daemon does not implement the operation" / "this daemon has no ...
     * backend"), as opposed to a part of it declining (a diagnostics source that does not serve
     * a topic). An empty reason counts as unknown (older daemons).
     */
    public static boolean unknownOperation(String reason) {
        String r = reason == null ? "" : reason.trim();
        return r.isEmpty() || r.startsWith("this daemon ") || r.startsWith("unknown operation");
    }

    /** The CLI's {@code --user N} (empty for the main user). */
    public static String userFlag(int user) {
        return user == 0 ? "" : " --user " + user;
    }

    /** Versions compare without a leading "v" (as the setup check and the module zip names do). */
    public static boolean sameVersion(String a, String b) {
        return strip(a).equals(strip(b));
    }

    private static String strip(String v) {
        return v.startsWith("v") ? v.substring(1) : v;
    }

    /** Perfetto buffer sizes offered (MiB; 0 = the daemon's default, 32 MiB), like --buffer-mb. */
    public static final int[] BUFFER_MB = {0, 8, 16, 64, 128, 256};

    /** PerfTraceRequest.buffer_kb for a --buffer-mb value (0 = default; 1-256 MiB). */
    public static int bufferKb(int mib) {
        if (mib < 0 || mib > 256) throw new IllegalArgumentException("buffer " + mib + " MiB: 1-256 (0 = default)");
        return mib * 1024;
    }
}
