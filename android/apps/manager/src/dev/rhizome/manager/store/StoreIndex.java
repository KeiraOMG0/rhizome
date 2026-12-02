package dev.rhizome.manager.store;

import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * The repository index, format 1 (docs/STORE.md#index-format), and its validation: the same
 * rules as crates/store/src/index.rs. Parse only bytes whose signature verified
 * ({@link StoreRules#verifyIndex}). Unknown fields are ignored; a higher format is refused.
 */
public final class StoreIndex {
    public static final int FORMAT = 1;
    public static final long MAX_INDEX_BYTES = 4L * 1024 * 1024;
    public static final long MAX_SIG_BYTES = 1024;
    public static final long MAX_APK_BYTES = 200L * 1024 * 1024;
    static final int MAX_MODULES = 1000;
    static final int MAX_VERSIONS = 100;

    public final String name;
    public final String maintainer;
    public final List<Module> modules;

    private StoreIndex(String name, String maintainer, List<Module> modules) {
        this.name = name;
        this.maintainer = maintainer;
        this.modules = Collections.unmodifiableList(modules);
    }

    public static final class Module {
        public final String pkg, name, description, author, license, sourceUrl;
        /** "normal" or "root". */
        public final String kind;
        /** Newest (highest version code) first. */
        public final List<Version> versions;

        Module(String pkg, String name, String description, String author, String license, String sourceUrl, String kind, List<Version> versions) {
            this.pkg = pkg;
            this.name = name;
            this.description = description;
            this.author = author;
            this.license = license;
            this.sourceUrl = sourceUrl;
            this.kind = kind;
            List<Version> v = new ArrayList<>(versions);
            v.sort((a, b) -> Long.compare(b.versionCode, a.versionCode));
            this.versions = Collections.unmodifiableList(v);
        }

        public boolean root() {
            return "root".equals(kind);
        }
    }

    public static final class Version {
        public final long versionCode;
        public final String versionName, minDaemonVersion, apkUrl, sha256, certSha256, changelog;
        public final long size;

        Version(long versionCode, String versionName, String minDaemonVersion, String apkUrl, long size, String sha256, String certSha256, String changelog) {
            this.versionCode = versionCode;
            this.versionName = versionName;
            this.minDaemonVersion = minDaemonVersion;
            this.apkUrl = apkUrl;
            this.size = size;
            this.sha256 = sha256;
            this.certSha256 = certSha256;
            this.changelog = changelog;
        }
    }

    public Module find(String pkg) {
        for (Module m : modules) if (m.pkg.equals(pkg)) return m;
        return null;
    }

    private static StoreException bad(String s) {
        return new StoreException("invalid repository index: " + s);
    }

    /** Parses and validates index bytes. */
    public static StoreIndex parse(byte[] bytes) throws StoreException {
        if (bytes.length > MAX_INDEX_BYTES) throw bad("larger than " + MAX_INDEX_BYTES + " bytes");
        String text;
        try {
            text = StandardCharsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
                    .onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes)).toString();
        } catch (CharacterCodingException e) {
            throw bad("not UTF-8");
        }
        Object root = Json.parse(text);
        if (!(root instanceof Map)) throw bad("not a JSON object");
        Map<?, ?> o = (Map<?, ?>) root;
        Object f = o.get("format");
        if (f == null) throw bad("no `format` field");
        if (!(f instanceof Long)) throw bad("`format` is not a number");
        if ((Long) f != FORMAT) throw bad("format " + f + " is newer than this manager understands (" + FORMAT + "); update the manager");
        String name = str(o, "name", true);
        String maintainer = str(o, "maintainer", false);
        text("name", name, 100, true);
        text("maintainer", maintainer, 100, false);
        List<?> mods = list(o, "modules");
        if (mods.size() > MAX_MODULES) throw bad("more than " + MAX_MODULES + " modules");
        List<Module> out = new ArrayList<>();
        Set<String> seen = new HashSet<>();
        for (Object mo : mods) {
            if (!(mo instanceof Map)) throw bad("a module is not an object");
            Map<?, ?> m = (Map<?, ?>) mo;
            String pkg = str(m, "package", true);
            if (!validPackage(pkg)) throw bad("`" + pkg + "` is not a valid package name");
            if (!seen.add(pkg)) throw bad(pkg + " is listed twice");
            String mname = str(m, "name", true), desc = str(m, "description", false), author = str(m, "author", false);
            String license = str(m, "license", false), source = str(m, "source_url", false), kind = str(m, "kind", true);
            text(pkg + ".name", mname, 100, true);
            text(pkg + ".description", desc, 1000, false);
            text(pkg + ".author", author, 100, false);
            text(pkg + ".license", license, 64, false);
            if (!source.isEmpty()) {
                try {
                    StoreRules.checkHttps(source);
                } catch (StoreException e) {
                    throw bad(pkg + ".source_url: " + e.getMessage());
                }
            }
            if (!kind.equals("normal") && !kind.equals("root")) throw bad(pkg + ".kind must be normal or root");
            List<?> vers = list(m, "versions");
            if (vers.isEmpty() || vers.size() > MAX_VERSIONS) throw bad(pkg + ": 1 to " + MAX_VERSIONS + " versions required");
            List<Version> vs = new ArrayList<>();
            Set<Long> codes = new HashSet<>();
            for (Object vo : vers) {
                if (!(vo instanceof Map)) throw bad("a version is not an object");
                Map<?, ?> v = (Map<?, ?>) vo;
                long code = num(v, "version_code");
                String at = pkg + " " + code + ".";
                if (code <= 0) throw bad(pkg + ": version_code must be positive");
                if (!codes.add(code)) throw bad(pkg + ": version_code " + code + " is listed twice");
                String vname = str(v, "version_name", true), min = str(v, "min_daemon_version", false);
                String apk = str(v, "apk_url", true), sha = str(v, "sha256", true), cert = str(v, "cert_sha256", true);
                String log = str(v, "changelog", false);
                long size = num(v, "size");
                text(at + "version_name", vname, 64, false);
                if (!min.isEmpty() && !validDotted(min)) throw bad(at + "min_daemon_version: `" + min + "` is not a version like 0.9.0");
                try {
                    if (apk.contains("://")) StoreRules.checkHttps(apk);
                    else StoreRules.checkRelative(apk);
                } catch (StoreException e) {
                    throw bad(at + "apk_url: " + e.getMessage());
                }
                if (size <= 0 || size > MAX_APK_BYTES) throw bad(at + "size must be 1.." + MAX_APK_BYTES);
                if (!hex64(sha)) throw bad(at + "sha256: 64 lowercase hex characters expected");
                if (!hex64(cert)) throw bad(at + "cert_sha256: 64 lowercase hex characters expected");
                text(at + "changelog", log, 4000, false);
                vs.add(new Version(code, vname, min, apk, size, sha, cert, log));
            }
            out.add(new Module(pkg, mname, desc, author, license, source, kind, vs));
        }
        return new StoreIndex(name, maintainer, out);
    }

    private static String str(Map<?, ?> o, String k, boolean required) throws StoreException {
        Object v = o.get(k);
        if (v == null) {
            if (required) throw bad("missing field `" + k + "`");
            return "";
        }
        if (!(v instanceof String)) throw bad("`" + k + "` is not a string");
        return (String) v;
    }

    private static long num(Map<?, ?> o, String k) throws StoreException {
        Object v = o.get(k);
        if (!(v instanceof Long)) throw bad("`" + k + "` is missing or not an integer");
        return (Long) v;
    }

    private static List<?> list(Map<?, ?> o, String k) throws StoreException {
        Object v = o.get(k);
        if (!(v instanceof List)) throw bad("`" + k + "` is missing or not an array");
        return (List<?>) v;
    }

    private static void text(String field, String s, int max, boolean required) throws StoreException {
        if (required && s.trim().isEmpty()) throw bad("`" + field + "` is empty");
        if (s.codePointCount(0, s.length()) > max) throw bad("`" + field + "` is longer than " + max + " characters");
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (Character.getType(c) == Character.CONTROL && c != '\n' && c != '\t') throw bad("`" + field + "` contains control characters");
        }
    }

    static boolean validPackage(String p) {
        if (p.length() > 255) return false;
        String[] segs = p.split("\\.", -1);
        if (segs.length < 2) return false;
        for (String s : segs) {
            if (s.isEmpty() || !isAsciiLetter(s.charAt(0))) return false;
            for (int i = 1; i < s.length(); i++) {
                char c = s.charAt(i);
                if (!isAsciiLetter(c) && !(c >= '0' && c <= '9') && c != '_') return false;
            }
        }
        return true;
    }

    private static boolean isAsciiLetter(char c) {
        return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z');
    }

    static boolean hex64(String s) {
        if (s.length() != 64) return false;
        for (int i = 0; i < 64; i++) {
            char c = s.charAt(i);
            if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'))) return false;
        }
        return true;
    }

    static boolean validDotted(String s) {
        String[] parts = s.split("\\.", -1);
        if (parts.length < 1 || parts.length > 4) return false;
        for (String p : parts) {
            if (p.isEmpty() || p.length() > 9) return false;
            for (int i = 0; i < p.length(); i++) if (p.charAt(i) < '0' || p.charAt(i) > '9') return false;
        }
        return true;
    }
}
