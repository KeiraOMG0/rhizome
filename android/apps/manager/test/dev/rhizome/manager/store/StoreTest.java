package dev.rhizome.manager.store;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.Arrays;
import java.util.Collections;

/**
 * Host unit test of the manager's store rules (plain java, no Android classes, no framework):
 * Ed25519 against RFC 8032 and against a signature made by the host tooling (ed25519-dalek,
 * crates/store/src/sig.rs `cross`), index validation, URL rules, version / update selection,
 * signer pinning, and the APK certificate reader. Run by scripts/build_apks.py.
 */
public final class StoreTest {
    private static int checks;

    private static void check(boolean ok, String what) {
        checks++;
        if (!ok) throw new AssertionError(what);
    }

    private static byte[] h(String s) {
        byte[] b = StoreRules.unhex(s, s.length() / 2);
        if (b == null && !s.isEmpty()) throw new IllegalArgumentException(s);
        return b == null ? new byte[0] : b;
    }

    private static void throwsStore(Runnable0 r, String what) {
        try {
            r.run();
        } catch (StoreException e) {
            checks++;
            return;
        } catch (Exception e) {
            throw new AssertionError(what + ": wrong exception " + e);
        }
        throw new AssertionError(what + ": expected a refusal");
    }

    interface Runnable0 {
        void run() throws Exception;
    }

    static final String[][] RFC8032 = {
            {"d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a", "",
                    "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"},
            {"3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c", "72",
                    "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00"},
            {"fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025", "af82",
                    "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a"},
    };

    static String repeat(char c, int n) {
        char[] a = new char[n];
        Arrays.fill(a, c);
        return new String(a);
    }

    /** Same text as crates/store/src/sig.rs cross_index(). */
    static String crossIndex() {
        return "{\"format\":1,\"name\":\"Cross-check\",\"maintainer\":\"\",\"modules\":[{\"package\":\"dev.rhizome.example\",\"name\":\"Example module\",\"kind\":\"root\",\"versions\":[{\"version_code\":9,\"version_name\":\"0.9.0\",\"apk_url\":\"apks/dev.rhizome.example-9.apk\",\"size\":1234,\"sha256\":\""
                + repeat('a', 64) + "\",\"cert_sha256\":\"" + repeat('b', 64) + "\"}]}]}";
    }

    static final String CROSS_SIG = "f7d364a72782b77132be82d67564931c716cf773140e46affca7e01bcff573c0325f5c0b64aa3c5e729fe88b89472079c9c5f0e1f643e2b0b6e757253059830b";

    static void ed25519() throws Exception {
        for (String[] v : RFC8032) {
            check(Ed25519.verify(h(v[0]), h(v[1]), h(v[2])), "rfc vector " + v[0]);
            byte[] msg = Arrays.copyOf(h(v[1]), h(v[1]).length + 1);
            check(!Ed25519.verify(h(v[0]), msg, h(v[2])), "extra message byte");
            for (int i : new int[]{0, 31, 32, 63}) {
                byte[] s = h(v[2]);
                s[i] ^= 1;
                check(!Ed25519.verify(h(v[0]), h(v[1]), s), "sig byte " + i);
            }
        }
        check(!Ed25519.verify(h(RFC8032[1][0]), h(RFC8032[0][1]), h(RFC8032[0][2])), "other key");
        // S = L (non-canonical)
        byte[] s = h(RFC8032[0][2]);
        System.arraycopy(h("edd3f55c1a631258d69cf7a2def9de1400000000000000000000000000000010"), 0, s, 32, 32);
        check(!Ed25519.verify(h(RFC8032[0][0]), new byte[0], s), "S >= L");
        byte[] identity = new byte[32];
        identity[0] = 1;
        check(!Ed25519.validPublicKey(identity), "small-order key");
        check(!Ed25519.verify(h(RFC8032[0][0]), new byte[0], new byte[63]), "short sig");
        // y >= p is not canonical
        byte[] big = h("edffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f");
        check(!Ed25519.validPublicKey(big), "y = p");

        // cross-implementation: signed by ed25519-dalek on the host
        byte[] key = StoreRules.parseKey(RFC8032[0][0]);
        byte[] ix = crossIndex().getBytes(StandardCharsets.UTF_8);
        StoreRules.verifyIndex(key, ix, (CROSS_SIG + "\n").getBytes(StandardCharsets.US_ASCII));
        StoreRules.verifyIndex(key, ix, CROSS_SIG.toUpperCase().getBytes(StandardCharsets.US_ASCII));
        byte[] t = ix.clone();
        t[20] ^= 1;
        throwsStore(() -> StoreRules.verifyIndex(key, t, CROSS_SIG.getBytes(StandardCharsets.US_ASCII)), "tampered index");
        throwsStore(() -> StoreRules.verifyIndex(key, ix, "00".getBytes(StandardCharsets.US_ASCII)), "short sig file");
        StoreIndex parsed = StoreIndex.parse(ix);
        check(parsed.modules.get(0).root() && parsed.modules.get(0).versions.get(0).size == 1234, "cross index parses");
        check(StoreRules.fingerprint(key).equals("21fe 31df a154 a261 626b f854 046f d227"), "fingerprint matches the Rust side");
        throwsStore(() -> StoreRules.parseKey("00"), "short key");
        throwsStore(() -> StoreRules.parseKey(StoreRules.hex(identity)), "identity key");
    }

    static String sample() {
        return "{\"format\":1,\"name\":\"Test repo\",\"maintainer\":\"Someone\",\"future\":{\"x\":[1,2.5,true,null]},\"modules\":[{\"package\":\"dev.rhizome.example\",\"name\":\"Example module\","
                + "\"description\":\"Says hello as root.\",\"author\":\"Rhizome\",\"license\":\"MIT\",\"source_url\":\"https://example.org/src\",\"kind\":\"root\",\"versions\":["
                + "{\"version_code\":8,\"version_name\":\"0.8.0\",\"apk_url\":\"https://cdn.example.org/x-8.apk\",\"size\":1000,\"sha256\":\"" + repeat('c', 64) + "\",\"cert_sha256\":\"" + repeat('b', 64) + "\"},"
                + "{\"version_code\":9,\"version_name\":\"0.9.0\",\"min_daemon_version\":\"0.9.0\",\"apk_url\":\"apks/dev.rhizome.example-9.apk\",\"size\":1234,\"sha256\":\"" + repeat('a', 64)
                + "\",\"cert_sha256\":\"" + repeat('b', 64) + "\",\"changelog\":\"First.\\nSecond \\u00e9.\"}]}]}";
    }

    static StoreIndex parse(String s) throws StoreException {
        return StoreIndex.parse(s.getBytes(StandardCharsets.UTF_8));
    }

    static void index() throws Exception {
        StoreIndex ix = parse(sample());
        StoreIndex.Module m = ix.modules.get(0);
        check(ix.name.equals("Test repo") && m.pkg.equals("dev.rhizome.example") && m.root(), "fields");
        check(m.versions.get(0).versionCode == 9 && m.versions.get(1).versionCode == 8, "newest first");
        check(m.versions.get(0).changelog.equals("First.\nSecond é."), "escapes");
        String s = sample();
        String[][] bad = {
                {"\"format\":1", "\"format\":2"},
                {"\"format\":1,", ""},
                {"\"name\":\"Test repo\"", "\"name\":\" \""},
                {"Says hello as root.", "a\\u001b[31m"},
                {"\"package\":\"dev.rhizome.example\"", "\"package\":\"nodots\""},
                {"\"package\":\"dev.rhizome.example\"", "\"package\":\"a.b-c\""},
                {"\"source_url\":\"https://example.org/src\"", "\"source_url\":\"http://example.org\""},
                {"\"kind\":\"root\"", "\"kind\":\"system\""},
                {"\"version_code\":8", "\"version_code\":9"},
                {"\"version_code\":8", "\"version_code\":0"},
                {"\"version_code\":8", "\"version_code\":\"8\""},
                {"\"min_daemon_version\":\"0.9.0\"", "\"min_daemon_version\":\"v1\""},
                {"https://cdn.example.org/x-8.apk", "http://cdn.example.org/x-8.apk"},
                {"apks/dev.rhizome.example-9.apk", "../x.apk"},
                {"\"size\":1000", "\"size\":0"},
                {"\"size\":1000", "\"size\":209715201"},
                {"\"sha256\":\"" + repeat('c', 64), "\"sha256\":\"" + repeat('C', 64)},
                {"\"sha256\":\"" + repeat('c', 64), "\"sha256\":\"" + repeat('c', 63)},
                {"\"name\":\"Test repo\",", "\"name\":\"Test repo\",\"name\":\"dup\","},
        };
        for (String[] b : bad) {
            String t = s.replaceFirst(java.util.regex.Pattern.quote(b[0]), java.util.regex.Matcher.quoteReplacement(b[1]));
            check(!t.equals(s), "mutation applies: " + b[0]);
            throwsStore(() -> parse(t), "refused: " + b[1]);
        }
        String dup = s.replace("]}]}", "]},{\"package\":\"dev.rhizome.example\",\"name\":\"x\",\"kind\":\"normal\",\"versions\":[]}]}");
        throwsStore(() -> parse(dup), "duplicate package");
        throwsStore(() -> parse("not json"), "not json");
        throwsStore(() -> parse(sample() + "x"), "trailing");
        throwsStore(() -> StoreIndex.parse(new byte[]{(byte) 0xff, '{'}), "not utf-8");
        throwsStore(() -> StoreIndex.parse(new byte[(int) StoreIndex.MAX_INDEX_BYTES + 1]), "too large");
        check(parse("{\"format\":1,\"name\":\"ok\",\"modules\":[]}").modules.isEmpty(), "empty repo");
        StringBuilder deep = new StringBuilder();
        for (int i = 0; i < 200; i++) deep.append('[');
        throwsStore(() -> Json.parse(deep.toString()), "too deep");
    }

    static void urls() throws Exception {
        for (String ok : new String[]{"https://example.org/repo/index.json", "HTTPS://example.org", "https://example.org:8443/x", "https://[::1]:443/x", "https://h/x?y=1#z"}) {
            StoreRules.checkHttps(ok);
            checks++;
        }
        for (String b : new String[]{"http://example.org/index.json", "ftp://example.org/x", "file:///sdcard/index.json", "example.org/index.json", "https://",
                "https:///path", "https://user:pw@example.org/x", "https://example.org:/x", "https://example.org:80a/x", "https://exa mple.org/x",
                "https://example.org/\nx", "javascript://x", "content://x"}) {
            throwsStore(() -> StoreRules.checkHttps(b), b);
        }
        check(StoreRules.indexUrl("https://h/repo").equals("https://h/repo/index.json"), "folder");
        check(StoreRules.indexUrl("https://h/repo/").equals("https://h/repo/index.json"), "folder/");
        check(StoreRules.indexUrl(" https://h/r/custom.JSON ").equals("https://h/r/custom.JSON"), "json");
        check(StoreRules.indexUrl("https://h/r/index.json?token=1").equals("https://h/r/index.json?token=1"), "query");
        throwsStore(() -> StoreRules.indexUrl("https://h/r?x=1"), "query folder");
        check(StoreRules.sigUrl("https://h/r/index.json").equals("https://h/r/index.json.sig"), "sig");
        check(StoreRules.sigUrl("https://h/r/index.json?t=1").equals("https://h/r/index.json.sig?t=1"), "sig query");
        String idx = "https://h.example/a/b/index.json";
        check(StoreRules.resolve(idx, "apks/x-1.apk").equals("https://h.example/a/b/apks/x-1.apk"), "relative");
        check(StoreRules.resolve("https://h.example/index.json?t=1", "x.apk").equals("https://h.example/x.apk"), "relative query");
        check(StoreRules.resolve("https://h.example", "x.apk").equals("https://h.example/x.apk"), "no path");
        check(StoreRules.resolve(idx, "https://cdn.example/x.apk").equals("https://cdn.example/x.apk"), "absolute");
        for (String b : new String[]{"http://cdn.example/x.apk", "/abs/x.apk", "../x.apk", "a/../x.apk", "./x.apk", "a//x.apk", "a\\x.apk", "c:x.apk", "x.apk?y", "x%2e.apk", "a b.apk", "", "file:///x.apk"}) {
            throwsStore(() -> StoreRules.resolve(idx, b), "resolve " + b);
        }
    }

    static StoreRules.Installed inst(long code, String cert) {
        return new StoreRules.Installed(code, "v" + code, Collections.singletonList(cert));
    }

    static void selection() throws Exception {
        check(StoreRules.versionCmp("0.10.0", "0.9.1") > 0, "0.10 > 0.9.1");
        check(StoreRules.versionCmp("0.9", "0.9.0") == 0, "0.9 == 0.9.0");
        check(StoreRules.versionCmp("1.2-rc1", "1.2") == 0, "rc");
        check(StoreRules.versionCmp("0.9.0", "1") < 0, "0.9 < 1");
        check(StoreRules.versionCmp("99999999999999999999999", "1") > 0, "huge");
        StoreIndex.Module m = parse(sample()).modules.get(0);
        check(StoreRules.latest(m, null).versionCode == 9, "latest any");
        check(StoreRules.latest(m, "0.10.1").versionCode == 9, "latest new daemon");
        check(StoreRules.latest(m, "0.8.5").versionCode == 8, "latest old daemon");
        String b = repeat('b', 64);
        StoreRules.UpdateCheck c = StoreRules.updateFor(m, inst(8, b), "0.9.0");
        check(c.state == StoreRules.AVAILABLE && c.version.versionCode == 9, "available");
        check(StoreRules.updateFor(m, inst(9, b), "0.9.0").state == StoreRules.UP_TO_DATE, "up to date");
        check(StoreRules.updateFor(m, inst(12, b), "0.9.0").state == StoreRules.UP_TO_DATE, "newer installed");
        check(StoreRules.updateFor(m, inst(8, b), "0.8.0").state == StoreRules.UP_TO_DATE, "old daemon");
        c = StoreRules.updateFor(m, inst(8, repeat('d', 64)), null);
        check(c.state == StoreRules.BLOCKED && c.reason.contains("signed by"), "signer change blocked");
        check(StoreRules.updateFor(m, inst(8, repeat('B', 64)), null).state == StoreRules.AVAILABLE, "case-insensitive cert");
        StoreIndex.Version v9 = m.versions.get(0);
        StoreRules.checkInstall(null, v9);
        StoreRules.checkInstall(inst(8, b), v9);
        throwsStore(() -> StoreRules.checkInstall(inst(9, b), v9), "same version");
        throwsStore(() -> StoreRules.checkInstall(inst(10, b), v9), "downgrade");
        throwsStore(() -> StoreRules.checkInstall(inst(8, repeat('e', 64)), v9), "other signer");
        throwsStore(() -> StoreRules.checkInstall(new StoreRules.Installed(1, "", Collections.emptyList()), v9), "unknown signer");
    }

    static byte[] lpv(byte[] x) {
        ByteBuffer b = ByteBuffer.allocate(4 + x.length).order(ByteOrder.LITTLE_ENDIAN);
        b.putInt(x.length).put(x);
        return b.array();
    }

    static byte[] cat(byte[]... parts) {
        ByteArrayOutputStream o = new ByteArrayOutputStream();
        for (byte[] p : parts) o.write(p, 0, p.length);
        return o.toByteArray();
    }

    /** Same shape as apksig.rs tests::fake_apk. */
    static byte[] fakeApk(int scheme, byte[] cert) {
        byte[] signedData = cat(lpv("digests".getBytes()), lpv(lpv(cert)), lpv("attrs".getBytes()));
        byte[] signer = cat(lpv(signedData), lpv("sigs".getBytes()), lpv("pubkey".getBytes()));
        byte[] value = lpv(lpv(signer));
        ByteBuffer pair = ByteBuffer.allocate(12 + value.length).order(ByteOrder.LITTLE_ENDIAN);
        pair.putLong(value.length + 4).putInt(scheme).put(value);
        ByteBuffer other = ByteBuffer.allocate(16).order(ByteOrder.LITTLE_ENDIAN);
        other.putLong(8).putInt(0x42727574).putInt(0);
        byte[] pairs = cat(other.array(), pair.array());
        long size = pairs.length + 24;
        ByteBuffer blk = ByteBuffer.allocate(8 + pairs.length + 8 + 16).order(ByteOrder.LITTLE_ENDIAN);
        blk.putLong(size).put(pairs).putLong(size).put("APK Sig Block 42".getBytes(StandardCharsets.US_ASCII));
        byte[] head = cat("PK\u0003\u0004 local file data".getBytes(StandardCharsets.US_ASCII), blk.array());
        ByteBuffer eocd = ByteBuffer.allocate(22).order(ByteOrder.LITTLE_ENDIAN);
        eocd.putInt(0x06054b50).put(new byte[12]).putInt(head.length).putShort((short) 0);
        return cat(head, eocd.array());
    }

    static void apkCert() throws Exception {
        File f = File.createTempFile("storetest", ".apk");
        try {
            for (int scheme : new int[]{0x7109871a, 0xf05368c0}) {
                Files.write(f.toPath(), fakeApk(scheme, "CERT-DER".getBytes()));
                check(ApkCert.sha256(f).equals(StoreRules.sha256Hex("CERT-DER".getBytes())), "cert of scheme " + scheme);
            }
            byte[] apk = fakeApk(0x7109871a, "C".getBytes());
            for (int i = 0; i < apk.length; i++) {
                byte[] a = apk.clone();
                a[i] ^= (byte) 0xff;
                Files.write(f.toPath(), a);
                try {
                    ApkCert.sha256(f);
                } catch (StoreException expected) {
                    // corrupt input is refused, never a crash
                }
            }
            Files.write(f.toPath(), "garbage".getBytes());
            throwsStore(() -> ApkCert.sha256(f), "not a zip");
        } finally {
            if (!f.delete()) f.deleteOnExit();
        }
    }

    public static void main(String[] args) throws Exception {
        ed25519();
        index();
        urls();
        selection();
        apkCert();
        System.out.println("StoreTest: " + checks + " checks passed");
    }
}
