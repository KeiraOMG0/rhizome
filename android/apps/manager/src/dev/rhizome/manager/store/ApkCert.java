package dev.rhizome.manager.store;

import java.io.File;
import java.io.IOException;
import java.io.RandomAccessFile;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;

/**
 * SHA-256 of an APK's signing certificate from its APK Signing Block (v3.1 / v3, else v2): a
 * port of the daemon's android/daemon/src/apksig.rs, so the manager checks a downloaded APK
 * the same way the daemon pins modules. It only reads the certificate; PackageManager verifies
 * the signatures when it installs.
 */
public final class ApkCert {
    private static final int EOCD_MAGIC = 0x06054b50;
    private static final byte[] MAGIC = "APK Sig Block 42".getBytes(java.nio.charset.StandardCharsets.US_ASCII);
    private static final int[] IDS = {0x1b93ad61, 0xf05368c0, 0x7109871a}; // v3.1, v3, v2
    private static final long MAX_BLOCK = 16L * 1024 * 1024;

    private ApkCert() {}

    public static String sha256(File apk) throws StoreException {
        try (RandomAccessFile f = new RandomAccessFile(apk, "r")) {
            return StoreRules.sha256Hex(firstCert(f));
        } catch (IOException e) {
            throw new StoreException("APK: cannot read the signing certificate: " + e.getMessage());
        }
    }

    static StoreException bad(String s) {
        return new StoreException("APK: signing certificate: " + s);
    }

    static byte[] firstCert(RandomAccessFile f) throws IOException, StoreException {
        long len = f.length();
        int tailLen = (int) Math.min(len, 22 + 65535);
        byte[] tail = new byte[tailLen];
        f.seek(len - tailLen);
        f.readFully(tail);
        ByteBuffer t = ByteBuffer.wrap(tail).order(ByteOrder.LITTLE_ENDIAN);
        long cd = -1;
        for (int i = tailLen - 22; i >= 0; i--) {
            if (t.getInt(i) == EOCD_MAGIC && i + 22 + (t.getShort(i + 20) & 0xffff) == tailLen) {
                cd = t.getInt(i + 16) & 0xffffffffL;
                break;
            }
        }
        if (cd < 0) throw bad("not a zip file");
        if (cd < 32 || cd > len) throw bad("no APK signing block (v1-only or unsigned APK)");
        byte[] footer = new byte[24];
        f.seek(cd - 24);
        f.readFully(footer);
        for (int i = 0; i < 16; i++) if (footer[8 + i] != MAGIC[i]) throw bad("no APK signing block (v1-only or unsigned APK)");
        long size = ByteBuffer.wrap(footer).order(ByteOrder.LITTLE_ENDIAN).getLong(0);
        if (size < 24 || size > MAX_BLOCK || size + 8 > cd) throw bad("malformed block size");
        f.seek(cd - size - 8);
        byte[] lead = new byte[8];
        f.readFully(lead);
        if (ByteBuffer.wrap(lead).order(ByteOrder.LITTLE_ENDIAN).getLong(0) != size) throw bad("size fields differ");
        byte[] pairs = new byte[(int) (size - 24)];
        f.readFully(pairs);
        for (int id : IDS) {
            ByteBuffer v = findPair(pairs, id);
            if (v != null) return certFromScheme(v);
        }
        throw bad("no v2/v3 signature in the signing block");
    }

    static ByteBuffer findPair(byte[] pairs, int want) throws StoreException {
        ByteBuffer p = ByteBuffer.wrap(pairs).order(ByteOrder.LITTLE_ENDIAN);
        while (p.hasRemaining()) {
            if (p.remaining() < 12) throw bad("pair header");
            long len = p.getLong();
            if (len < 4 || len > p.remaining()) throw bad("pair length");
            int id = p.getInt();
            int n = (int) len - 4;
            if (id == want) {
                ByteBuffer v = p.slice().order(ByteOrder.LITTLE_ENDIAN);
                v.limit(n);
                return v;
            }
            p.position(p.position() + n);
        }
        return null;
    }

    private static ByteBuffer lp(ByteBuffer b) throws StoreException {
        if (b.remaining() < 4) throw bad("length prefix");
        int n = b.getInt();
        if (n < 0 || n > b.remaining()) throw bad("length exceeds buffer");
        ByteBuffer out = b.slice().order(ByteOrder.LITTLE_ENDIAN);
        out.limit(n);
        b.position(b.position() + n);
        return out;
    }

    static byte[] certFromScheme(ByteBuffer v) throws StoreException {
        ByteBuffer signers = lp(v);
        ByteBuffer signer = lp(signers);
        ByteBuffer signedData = lp(signer);
        lp(signedData); // digests
        ByteBuffer certs = lp(signedData);
        ByteBuffer cert = lp(certs);
        if (!cert.hasRemaining()) throw bad("empty certificate");
        byte[] out = new byte[cert.remaining()];
        cert.get(out);
        return out;
    }
}
