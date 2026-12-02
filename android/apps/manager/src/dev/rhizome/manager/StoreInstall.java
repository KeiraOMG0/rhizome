package dev.rhizome.manager;

import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageInfo;

import java.io.File;
import java.io.FileInputStream;
import java.io.InputStream;
import java.util.ArrayList;
import java.util.List;
import java.util.function.BooleanSupplier;
import java.util.function.Consumer;

import dev.rhizome.client.DaemonClient;
import dev.rhizome.manager.store.ApkCert;
import dev.rhizome.manager.store.Fetch;
import dev.rhizome.manager.store.StoreException;
import dev.rhizome.manager.store.StoreIndex;
import dev.rhizome.manager.store.StoreRules;
import dev.rhizome.proto.Protocol.AppDetail;
import dev.rhizome.proto.Protocol.AppOpResult;

/**
 * Store plumbing for {@link StoreTab}: the trusted repository list (app preferences), fetching
 * and verifying an index, and installing one module version (docs/STORE.md). Network calls run
 * on the caller's background thread; the daemon only sees fs.push + apps.install.
 */
final class StoreInstall {
    private StoreInstall() {}

    /** A trusted repository: index URL, Ed25519 key (hex) and the index name when added. */
    static final class Repo {
        final String url, key, name;

        Repo(String url, String key, String name) {
            this.url = url;
            this.key = key;
            this.name = name;
        }

        String title() {
            return name.isEmpty() ? url : name;
        }
    }

    private static SharedPreferences prefs(Context ctx) {
        return ctx.getSharedPreferences("store", Context.MODE_PRIVATE);
    }

    static List<Repo> repos(Context ctx) {
        List<Repo> out = new ArrayList<>();
        for (String line : prefs(ctx).getString("repos", "").split("\n")) {
            String[] f = line.split("\t", -1);
            if (f.length == 3 && !f[0].isEmpty()) out.add(new Repo(f[0], f[1], f[2]));
        }
        return out;
    }

    static void saveRepos(Context ctx, List<Repo> repos) {
        StringBuilder b = new StringBuilder();
        for (Repo r : repos) {
            // names come from a verified index but may hold anything printable: keep the format intact
            b.append(r.url).append('\t').append(r.key).append('\t').append(r.name.replace('\t', ' ').replace('\n', ' ')).append('\n');
        }
        prefs(ctx).edit().putString("repos", b.toString()).apply();
    }

    /** Fetches index.json and index.json.sig, verifies the signature with the key, then parses. */
    static StoreIndex fetchIndex(String indexUrl, String keyHex) throws StoreException {
        byte[] key = StoreRules.parseKey(keyHex);
        byte[] ix = Fetch.get(indexUrl, StoreIndex.MAX_INDEX_BYTES);
        byte[] sig = Fetch.get(StoreRules.sigUrl(indexUrl), StoreIndex.MAX_SIG_BYTES);
        StoreRules.verifyIndex(key, ix, sig);
        return StoreIndex.parse(ix);
    }

    /** What is installed of {@code pkg} (apps.info), or null when it is not installed. */
    static StoreRules.Installed installed(DaemonClient c, String pkg) throws Exception {
        try {
            AppDetail d = Daemon.appInfo(c, pkg);
            return new StoreRules.Installed(d.getSummary().getVersionCode(), d.getSummary().getVersionName(), d.getSigningCertSha256List());
        } catch (DaemonClient.DaemonException e) {
            if ("NOT_FOUND".equals(e.code)) return null;
            throw e;
        }
    }

    /**
     * Installs one version: capability check first, signer pin and no-downgrade check against
     * the installed package, download, verification (size, SHA-256, signing certificate, package
     * and version code all as the signed index says), then {@link #pushAndInstall}. Never enables.
     */
    static AppOpResult install(Context ctx, DaemonClient c, String indexUrl, StoreIndex.Module m, StoreIndex.Version v,
                               Consumer<String> status, Consumer<long[]> progress, BooleanSupplier cancelled) throws Exception {
        String cli = "rhizome store install " + m.pkg + " --version-code " + v.versionCode + " --confirm";
        Daemon.need(c, "packages.manage", "apps.install", cli);
        Daemon.need(c, "files.write", "fs.push", cli);
        String daemon = c.hello().getDaemonVersion();
        if (!StoreRules.compatible(v, daemon)) {
            throw new StoreException(m.pkg + " " + v.versionName + " needs daemon " + v.minDaemonVersion + " or newer (this one is " + daemon + "). Update the Rhizome module first.");
        }
        StoreRules.checkInstall(installed(c, m.pkg), v);

        String url = StoreRules.resolve(indexUrl, v.apkUrl);
        File f = new File(ctx.getCacheDir(), "store-" + m.pkg + "-" + v.versionCode + ".apk");
        try {
            status.accept("Downloading " + m.pkg + " " + v.versionName + "…");
            String sha = Fetch.download(url, v.size, f, got -> progress.accept(new long[]{got, v.size}), cancelled);
            if (!sha.equals(v.sha256)) throw new StoreException("APK: SHA-256 " + sha + " does not match the signed index (" + v.sha256 + ")");
            String cert = ApkCert.sha256(f);
            if (!cert.equals(v.certSha256)) throw new StoreException("APK: signed by " + cert + ", the index says " + v.certSha256);
            PackageInfo pi = ctx.getPackageManager().getPackageArchiveInfo(f.getPath(), 0);
            if (pi == null) throw new StoreException("APK: Android cannot read the downloaded file");
            if (!m.pkg.equals(pi.packageName) || pi.getLongVersionCode() != v.versionCode) {
                throw new StoreException("APK: contains " + pi.packageName + " " + pi.getLongVersionCode() + " but the index says " + m.pkg + " " + v.versionCode);
            }
            if (cancelled.getAsBoolean()) throw new Daemon.Cancelled();
            status.accept("Installing " + m.pkg + "…");
            return pushAndInstall(c, f, sent -> progress.accept(new long[]{sent, f.length()}));
        } finally {
            if (f.exists() && !f.delete()) f.deleteOnExit();
        }
    }

    /**
     * The one place the store hands a verified APK to the daemon. Today: fs.push to
     * /data/local/tmp, then apps.install with delete_after (same path as Apps › Install APK).
     * Switch here when apps.install accepts an upload stream.
     */
    static AppOpResult pushAndInstall(DaemonClient c, File apk, Consumer<Long> progress) throws Exception {
        try (InputStream in = new FileInputStream(apk)) {
            return Daemon.installApk(c, in, apk.length(), false, progress);
        }
    }
}
