package dev.rhizome.manager.store;

import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.List;
import java.util.Locale;

/**
 * The store's rules, ported from crates/store (url.rs, sig.rs, select.rs) so the manager and
 * the CLI decide the same way: HTTPS-only URLs, index signature verification, the key
 * fingerprint, version comparison, update selection and signer pinning (docs/STORE.md).
 */
public final class StoreRules {
    public static final int MAX_URL_LEN = 2048;

    private StoreRules() {}

    private static StoreException url(String s) {
        return new StoreException("URL refused: " + s);
    }

    private static boolean spaceOrControl(char c) {
        return Character.isWhitespace(c) || Character.isSpaceChar(c) || Character.getType(c) == Character.CONTROL;
    }

    /** An absolute https:// URL with a host and no user info. */
    public static void checkHttps(String u) throws StoreException {
        if (u.length() > MAX_URL_LEN) throw url("longer than " + MAX_URL_LEN + " characters");
        for (int i = 0; i < u.length(); i++) if (spaceOrControl(u.charAt(i))) throw url("`" + u + "` contains whitespace or control characters");
        int se = u.indexOf("://");
        if (se < 0) throw url("`" + u + "` is not an absolute URL (expected https://...)");
        if (!u.substring(0, se).equalsIgnoreCase("https")) throw url("`" + u + "`: only https:// is allowed");
        String rest = u.substring(se + 3);
        int end = rest.length();
        for (char c : new char[]{'/', '?', '#'}) {
            int k = rest.indexOf(c);
            if (k >= 0 && k < end) end = k;
        }
        String authority = rest.substring(0, end);
        if (authority.contains("@")) throw url("`" + u + "`: credentials in URLs are not allowed");
        String host = authority;
        int colon = authority.lastIndexOf(':');
        if (colon >= 0 && !authority.endsWith("]")) {
            String port = authority.substring(colon + 1);
            if (port.isEmpty() || port.length() > 5) throw url("`" + u + "`: bad port");
            for (int i = 0; i < port.length(); i++) if (port.charAt(i) < '0' || port.charAt(i) > '9') throw url("`" + u + "`: bad port");
            host = authority.substring(0, colon);
        }
        if (host.isEmpty()) throw url("`" + u + "` has no host");
    }

    private static int queryStart(String u) {
        int q = u.indexOf('?'), h = u.indexOf('#');
        if (q < 0) return h < 0 ? u.length() : h;
        return h < 0 ? q : Math.min(q, h);
    }

    /** What the user typed -> the index URL (a folder gets /index.json). */
    public static String indexUrl(String input) throws StoreException {
        String in = input.trim();
        checkHttps(in);
        int pe = queryStart(in);
        if (in.substring(0, pe).toLowerCase(Locale.ROOT).endsWith(".json")) return in;
        if (pe != in.length()) throw url("`" + in + "`: give the index URL (…/index.json) when it has a query");
        String base = in;
        while (base.endsWith("/")) base = base.substring(0, base.length() - 1);
        return base + "/index.json";
    }

    public static String sigUrl(String indexUrl) {
        int pe = queryStart(indexUrl);
        return indexUrl.substring(0, pe) + ".sig" + indexUrl.substring(pe);
    }

    public static void checkRelative(String p) throws StoreException {
        if (p.isEmpty() || p.length() > 512) throw url("empty or too long relative APK path");
        if (p.startsWith("/")) throw url("`" + p + "`: relative APK paths must not start with /");
        for (int i = 0; i < p.length(); i++) {
            char c = p.charAt(i);
            if (spaceOrControl(c) || c == '\\' || c == ':' || c == '?' || c == '#' || c == '%') {
                throw url("`" + p + "`: only plain relative paths are allowed (no \\ : ? # % or spaces)");
            }
        }
        for (String seg : p.split("/", -1)) {
            if (seg.isEmpty() || seg.equals(".") || seg.equals("..")) throw url("`" + p + "`: empty, . or .. path segments are not allowed");
        }
    }

    /** An index's apk_url: absolute https, or relative to the index's folder. */
    public static String resolve(String indexUrl, String apkUrl) throws StoreException {
        if (apkUrl.contains("://")) {
            checkHttps(apkUrl);
            return apkUrl;
        }
        checkRelative(apkUrl);
        checkHttps(indexUrl);
        String base = indexUrl.substring(0, queryStart(indexUrl));
        int se = base.indexOf("://") + 3;
        int slash = base.lastIndexOf('/');
        String out = slash >= se ? base.substring(0, slash + 1) + apkUrl : base + "/" + apkUrl;
        checkHttps(out);
        return out;
    }

    // ---- keys and signatures (sig.rs)

    public static String hex(byte[] b) {
        StringBuilder s = new StringBuilder(b.length * 2);
        for (byte x : b) s.append(String.format(Locale.ROOT, "%02x", x & 0xff));
        return s.toString();
    }

    /** Hex (either case, surrounding whitespace ignored) of exactly {@code n} bytes, or null. */
    public static byte[] unhex(String s, int n) {
        String t = s.trim();
        if (t.length() != n * 2) return null;
        byte[] out = new byte[n];
        for (int i = 0; i < n; i++) {
            int hi = Character.digit(t.charAt(i * 2), 16), lo = Character.digit(t.charAt(i * 2 + 1), 16);
            if (hi < 0 || lo < 0 || t.charAt(i * 2) > 0x7f || t.charAt(i * 2 + 1) > 0x7f) return null;
            out[i] = (byte) (hi << 4 | lo);
        }
        return out;
    }

    public static String sha256Hex(byte[] data) {
        try {
            return hex(MessageDigest.getInstance("SHA-256").digest(data));
        } catch (NoSuchAlgorithmException e) {
            throw new IllegalStateException(e);
        }
    }

    /** A repository key: 32 bytes Ed25519 as 64 hex characters, not a small-order point. */
    public static byte[] parseKey(String hex) throws StoreException {
        byte[] k = unhex(hex, 32);
        if (k == null) throw new StoreException("A repository key is 64 hex characters (32 bytes, Ed25519).");
        if (!Ed25519.validPublicKey(k)) throw new StoreException("Not a valid Ed25519 public key.");
        return k;
    }

    /** First 16 bytes of SHA-256(key), hex, in groups of 4 (what the user compares). */
    public static String fingerprint(byte[] key) {
        String h = sha256Hex(key).substring(0, 32);
        StringBuilder b = new StringBuilder();
        for (int i = 0; i < 32; i += 4) {
            if (i > 0) b.append(' ');
            b.append(h, i, i + 4);
        }
        return b.toString();
    }

    /** Verifies index.json.sig (hex text) over the exact index bytes. */
    public static void verifyIndex(byte[] key, byte[] index, byte[] sigFile) throws StoreException {
        byte[] sig = unhex(new String(sigFile, StandardCharsets.US_ASCII), 64);
        if (sig == null) throw new StoreException("index signature: index.json.sig must hold 128 hex characters");
        if (!Ed25519.verify(key, index, sig)) {
            throw new StoreException("index signature: does not verify with the repository key (tampered index, or the key changed)");
        }
    }

    // ---- versions, updates, pinning (select.rs)

    /** Dotted numeric comparison: 0.10.0 > 0.9.1; missing parts are 0; leading digits per part. */
    public static int versionCmp(String a, String b) {
        String[] pa = a.split("\\.", -1), pb = b.split("\\.", -1);
        for (int i = 0; i < Math.max(pa.length, pb.length); i++) {
            int c = new java.math.BigInteger(digits(i < pa.length ? pa[i] : "")).compareTo(new java.math.BigInteger(digits(i < pb.length ? pb[i] : "")));
            if (c != 0) return c;
        }
        return 0;
    }

    private static String digits(String p) {
        int n = 0;
        while (n < p.length() && n < 18 && p.charAt(n) >= '0' && p.charAt(n) <= '9') n++;
        return n == 0 ? "0" : p.substring(0, n);
    }

    /** No minimum, unknown daemon version (null), or daemon >= minimum. */
    public static boolean compatible(StoreIndex.Version v, String daemonVersion) {
        return v.minDaemonVersion.isEmpty() || daemonVersion == null || versionCmp(daemonVersion, v.minDaemonVersion) >= 0;
    }

    /** Newest version that works with this daemon, or null. */
    public static StoreIndex.Version latest(StoreIndex.Module m, String daemonVersion) {
        for (StoreIndex.Version v : m.versions) if (compatible(v, daemonVersion)) return v; // newest first
        return null;
    }

    /** What is installed of a package. */
    public static final class Installed {
        public final long versionCode;
        public final String versionName;
        public final List<String> certs;

        public Installed(long versionCode, String versionName, List<String> certs) {
            this.versionCode = versionCode;
            this.versionName = versionName;
            this.certs = certs;
        }
    }

    public static final int UP_TO_DATE = 0, AVAILABLE = 1, BLOCKED = 2;

    public static final class UpdateCheck {
        public final int state;
        public final StoreIndex.Version version;
        public final String reason;

        UpdateCheck(int state, StoreIndex.Version version, String reason) {
            this.state = state;
            this.version = version;
            this.reason = reason;
        }
    }

    /** A newer version signed by another certificate is BLOCKED, never offered. */
    public static UpdateCheck updateFor(StoreIndex.Module m, Installed installed, String daemonVersion) {
        StoreIndex.Version v = latest(m, daemonVersion);
        if (v == null) {
            StoreIndex.Version newest = m.versions.get(0);
            if (newest.versionCode > installed.versionCode) {
                return new UpdateCheck(BLOCKED, newest, "needs daemon " + newest.minDaemonVersion + " or newer: update the Rhizome module first");
            }
            return new UpdateCheck(UP_TO_DATE, null, "");
        }
        if (v.versionCode <= installed.versionCode) return new UpdateCheck(UP_TO_DATE, null, "");
        try {
            checkSigner(installed, v.certSha256);
            return new UpdateCheck(AVAILABLE, v, "");
        } catch (StoreException e) {
            return new UpdateCheck(BLOCKED, v, e.getMessage());
        }
    }

    /** Installing over an installed package needs the same signing certificate. */
    public static void checkSigner(Installed installed, String wantCert) throws StoreException {
        if (installed == null) return;
        for (String c : installed.certs) if (c.equalsIgnoreCase(wantCert)) return;
        String have = installed.certs.isEmpty() ? "an unknown certificate" : String.join(", ", installed.certs);
        throw new StoreException("refused: the installed app is signed by " + have + ", the repository's APK by " + wantCert
                + "; a different signer can be a different author, so the store does not replace it");
    }

    /** Signer pin, and never a downgrade or a reinstall of the same version. */
    public static void checkInstall(Installed installed, StoreIndex.Version v) throws StoreException {
        checkSigner(installed, v.certSha256);
        if (installed == null) return;
        if (v.versionCode < installed.versionCode) {
            throw new StoreException("refused: version " + v.versionName + " (" + v.versionCode + ") is older than the installed "
                    + installed.versionName + " (" + installed.versionCode + "); the store never downgrades");
        }
        if (v.versionCode == installed.versionCode) {
            throw new StoreException("refused: version " + v.versionName + " (" + v.versionCode + ") is already installed");
        }
    }
}
