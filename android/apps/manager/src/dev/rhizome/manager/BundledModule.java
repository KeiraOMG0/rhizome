package dev.rhizome.manager;

import android.content.Context;
import android.net.Uri;
import android.os.Build;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.Arrays;
import java.util.Properties;

/**
 * The module zip bundled in the APK (assets/rhizome-module.zip, added by
 * {@code scripts/build_apks.py --bundle-module}; docs/ONBOARDING.md). The manager cannot flash
 * it (it has no root until the daemon runs): it saves it where the user picks
 * (ACTION_CREATE_DOCUMENT), or hands it read-only to a root manager app that installs zips.
 *
 * assets/rhizome-module.properties describes it ({@code version}, {@code abi}, {@code sha256},
 * {@code size}); every copy is checked against the SHA-256 while it is written.
 */
final class BundledModule {
    static final String ZIP = "rhizome-module.zip";
    static final String PROPS = "rhizome-module.properties";

    final String version;
    final String abi;
    final String sha256;
    final long size;

    private BundledModule(String version, String abi, String sha256, long size) {
        this.version = version;
        this.abi = abi;
        this.sha256 = sha256;
        this.size = size;
    }

    /** The bundled module, or null when this APK was built without one. */
    static BundledModule load(Context ctx) {
        try (InputStream in = ctx.getAssets().open(PROPS)) {
            Properties p = new Properties();
            p.load(new java.io.InputStreamReader(in, StandardCharsets.UTF_8));
            String v = p.getProperty("version", "");
            String sha = p.getProperty("sha256", "");
            if (v.isEmpty() || sha.length() != 64) return null;
            return new BundledModule(v, p.getProperty("abi", "arm64-v8a"), sha, Long.parseLong(p.getProperty("size", "0")));
        } catch (IOException | NumberFormatException e) {
            return null;
        }
    }

    /** "rhizome-module-v<version>.zip" (the release asset's name). */
    String fileName() {
        return "rhizome-module-" + (version.startsWith("v") ? version : "v" + version) + (abi.equals("arm64-v8a") ? "" : "-" + abi) + ".zip";
    }

    /** Whether it is the module for this app's version (the build guarantees it; checked anyway). */
    boolean matches(String managerVersion) {
        return strip(version).equals(strip(managerVersion));
    }

    static String strip(String v) {
        return v.startsWith("v") ? v.substring(1) : v;
    }

    /** Whether this phone can run it (the module's daemon is built for one ABI). */
    boolean supportedHere() {
        return Arrays.asList(Build.SUPPORTED_ABIS).contains(abi);
    }

    /** Writes the zip to {@code uri} (a document the user created). */
    void saveTo(Context ctx, Uri uri) throws IOException {
        try (OutputStream out = ctx.getContentResolver().openOutputStream(uri, "wt")) {
            if (out == null) throw new IOException("cannot write the chosen file");
            copy(ctx, out);
        }
    }

    /** A verified copy in {@link ShareProvider#dir} (reused when already there). */
    File shareCopy(Context ctx) throws IOException {
        File f = new File(ShareProvider.dir(ctx), fileName());
        if (f.isFile() && f.length() == size && sha256(f).equals(sha256)) return f;
        File tmp = new File(f.getPath() + ".part");
        try (OutputStream out = new FileOutputStream(tmp)) {
            copy(ctx, out);
        }
        if (!tmp.renameTo(f)) {
            tmp.delete();
            throw new IOException("cannot store the module zip");
        }
        return f;
    }

    private void copy(Context ctx, OutputStream out) throws IOException {
        MessageDigest md = digest();
        long n = 0;
        try (InputStream in = ctx.getAssets().open(ZIP)) {
            byte[] buf = new byte[64 * 1024];
            int r;
            while ((r = in.read(buf)) > 0) {
                md.update(buf, 0, r);
                out.write(buf, 0, r);
                n += r;
            }
        }
        String got = Daemon.hex(md.digest());
        if (n != size || !got.equals(sha256)) throw new IOException("the bundled module zip is damaged (checksum mismatch); download it from GitHub instead");
    }

    private static String sha256(File f) throws IOException {
        MessageDigest md = digest();
        try (InputStream in = new java.io.FileInputStream(f)) {
            byte[] buf = new byte[64 * 1024];
            int r;
            while ((r = in.read(buf)) > 0) md.update(buf, 0, r);
        }
        return Daemon.hex(md.digest());
    }

    private static MessageDigest digest() throws IOException {
        try {
            return MessageDigest.getInstance("SHA-256");
        } catch (java.security.NoSuchAlgorithmException e) {
            throw new IOException(e);
        }
    }
}
