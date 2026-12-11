package dev.rhizome.manager.store;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.function.BooleanSupplier;
import java.util.function.LongConsumer;

import javax.net.ssl.HttpsURLConnection;

/**
 * HTTPS downloads for the Store screen (docs/STORE.md#networking). Only the manager uses the
 * network, never the daemon. HTTPS only (HttpURLConnection never follows a redirect to another
 * protocol, and the final URL is checked again), platform certificate validation, 15 s connect
 * and 30 s read timeouts, and a hard byte cap on every body. Call off the main thread.
 */
public final class Fetch {
    static final int CONNECT_MS = 15_000, READ_MS = 30_000;

    private Fetch() {}

    private static InputStream open(String u, long max) throws IOException, StoreException {
        StoreRules.checkHttps(u);
        HttpURLConnection c = (HttpURLConnection) new URL(u).openConnection();
        if (!(c instanceof HttpsURLConnection)) throw new StoreException("URL refused: only https:// is allowed");
        c.setConnectTimeout(CONNECT_MS);
        c.setReadTimeout(READ_MS);
        c.setInstanceFollowRedirects(true);
        c.setUseCaches(false);
        c.setRequestProperty("Accept-Encoding", "identity");
        c.setRequestProperty("User-Agent", "rhizome-manager");
        int code = c.getResponseCode();
        if (!"https".equalsIgnoreCase(c.getURL().getProtocol())) {
            c.disconnect();
            throw new StoreException("URL refused: redirected away from https");
        }
        if (code != 200) {
            c.disconnect();
            throw new StoreException("HTTP " + code + " for " + u);
        }
        long len = c.getContentLengthLong();
        if (len > max) {
            c.disconnect();
            throw new StoreException(u + ": " + len + " bytes is more than the " + max + " allowed");
        }
        return c.getInputStream();
    }

    private static StoreException net(String u, IOException e) {
        return new StoreException("Network error for " + u + ": " + e.getMessage(), e);
    }

    /** GET into memory, at most {@code max} bytes. */
    public static byte[] get(String u, long max) throws StoreException {
        try {
            return getRaw(u, max);
        } catch (IOException e) {
            throw net(u, e);
        }
    }

    private static byte[] getRaw(String u, long max) throws IOException, StoreException {
        try (InputStream in = open(u, max)) {
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            byte[] buf = new byte[16 * 1024];
            int n;
            while ((n = in.read(buf)) > 0) {
                out.write(buf, 0, n);
                if (out.size() > max) throw new StoreException(u + ": more than the " + max + " bytes allowed");
            }
            return out.toByteArray();
        }
    }

    /**
     * GET an APK of exactly {@code size} bytes into {@code dest}; returns its SHA-256 (hex).
     * {@code progress} gets bytes received; {@code cancelled} is polled between reads.
     */
    public static String download(String u, long size, File dest, LongConsumer progress, BooleanSupplier cancelled) throws StoreException {
        try {
            return downloadRaw(u, size, dest, progress, cancelled);
        } catch (IOException e) {
            throw net(u, e);
        }
    }

    private static String downloadRaw(String u, long size, File dest, LongConsumer progress, BooleanSupplier cancelled) throws IOException, StoreException {
        MessageDigest sha;
        try {
            sha = MessageDigest.getInstance("SHA-256");
        } catch (NoSuchAlgorithmException e) {
            throw new IllegalStateException(e);
        }
        long got = 0;
        try (InputStream in = open(u, size); OutputStream out = new FileOutputStream(dest)) {
            byte[] buf = new byte[64 * 1024];
            int n;
            while ((n = in.read(buf)) > 0) {
                if (cancelled.getAsBoolean()) throw new StoreException("cancelled");
                got += n;
                if (got > size) throw new StoreException("APK: larger than the " + size + " bytes the signed index says");
                out.write(buf, 0, n);
                sha.update(buf, 0, n);
                progress.accept(got);
            }
        }
        if (got != size) throw new StoreException("APK: got " + got + " bytes, the signed index says " + size);
        return StoreRules.hex(sha.digest());
    }
}
