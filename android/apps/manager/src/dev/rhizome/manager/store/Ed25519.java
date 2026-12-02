package dev.rhizome.manager.store;

import java.math.BigInteger;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.Arrays;

/**
 * Ed25519 signature verification (RFC 8032 section 5.1.7), pure Java.
 *
 * Why not java.security: Android's platform provider (Conscrypt) has Ed25519 only from API 33,
 * and the manager's minSdk is 29. Verification is all the manager needs (it never signs), so a
 * small reference-style implementation over BigInteger is enough: one verification per index
 * fetch, a few hundred milliseconds at worst on a phone. It is checked against the RFC 8032
 * test vectors and against signatures made by the host tooling (ed25519-dalek) in StoreTest.
 *
 * Strict, like dalek's verify_strict: S must be below L, the key and R must decode canonically
 * (y below p, no "negative zero" x), and neither may be a small-order point.
 */
public final class Ed25519 {
    private static final BigInteger P = BigInteger.ONE.shiftLeft(255).subtract(BigInteger.valueOf(19));
    private static final BigInteger L = BigInteger.ONE.shiftLeft(252).add(new BigInteger("27742317777372353535851937790883648493"));
    private static final BigInteger D = BigInteger.valueOf(-121665).multiply(BigInteger.valueOf(121666).modInverse(P)).mod(P);
    private static final BigInteger D2 = D.shiftLeft(1).mod(P);
    private static final BigInteger SQRT_M1 = BigInteger.valueOf(2).modPow(P.subtract(BigInteger.ONE).shiftRight(2), P);
    private static final BigInteger[] BASE;
    private static final BigInteger[] IDENTITY = {BigInteger.ZERO, BigInteger.ONE, BigInteger.ONE, BigInteger.ZERO};

    static {
        BigInteger y = BigInteger.valueOf(4).multiply(BigInteger.valueOf(5).modInverse(P)).mod(P);
        BigInteger x = recoverX(y, 0);
        BASE = new BigInteger[]{x, y, BigInteger.ONE, x.multiply(y).mod(P)};
    }

    private Ed25519() {}

    /** True when {@code sig} (64 bytes) is a valid signature of {@code msg} by {@code publicKey} (32 bytes). */
    public static boolean verify(byte[] publicKey, byte[] msg, byte[] sig) {
        if (publicKey == null || sig == null || publicKey.length != 32 || sig.length != 64) return false;
        BigInteger[] a = decode(publicKey);
        byte[] rBytes = Arrays.copyOfRange(sig, 0, 32);
        BigInteger[] r = decode(rBytes);
        if (a == null || r == null || smallOrder(a) || smallOrder(r)) return false;
        BigInteger s = le(Arrays.copyOfRange(sig, 32, 64));
        if (s.compareTo(L) >= 0) return false;
        MessageDigest sha;
        try {
            sha = MessageDigest.getInstance("SHA-512");
        } catch (NoSuchAlgorithmException e) {
            return false;
        }
        sha.update(rBytes);
        sha.update(publicKey);
        sha.update(msg);
        BigInteger h = le(sha.digest()).mod(L);
        BigInteger[] sb = mul(s, BASE);
        BigInteger[] rha = add(r, mul(h, a));
        return equal(sb, rha);
    }

    /** True when {@code publicKey} decodes to a point that is not of small order. */
    public static boolean validPublicKey(byte[] publicKey) {
        if (publicKey == null || publicKey.length != 32) return false;
        BigInteger[] a = decode(publicKey);
        return a != null && !smallOrder(a);
    }

    private static BigInteger le(byte[] b) {
        byte[] be = new byte[b.length + 1];
        for (int i = 0; i < b.length; i++) be[b.length - i] = b[i];
        return new BigInteger(be);
    }

    private static BigInteger recoverX(BigInteger y, int sign) {
        BigInteger y2 = y.multiply(y);
        BigInteger x2 = y2.subtract(BigInteger.ONE).multiply(D.multiply(y2).add(BigInteger.ONE).modInverse(P)).mod(P);
        if (x2.signum() == 0) return sign == 0 ? BigInteger.ZERO : null;
        BigInteger x = x2.modPow(P.add(BigInteger.valueOf(3)).shiftRight(3), P);
        if (x.multiply(x).subtract(x2).mod(P).signum() != 0) x = x.multiply(SQRT_M1).mod(P);
        if (x.multiply(x).subtract(x2).mod(P).signum() != 0) return null;
        if (x.testBit(0) != (sign == 1)) x = P.subtract(x);
        return x;
    }

    private static BigInteger[] decode(byte[] s) {
        byte[] c = s.clone();
        int sign = (c[31] >> 7) & 1;
        c[31] &= 0x7f;
        BigInteger y = le(c);
        if (y.compareTo(P) >= 0) return null;
        BigInteger x = recoverX(y, sign);
        if (x == null) return null;
        return new BigInteger[]{x, y, BigInteger.ONE, x.multiply(y).mod(P)};
    }

    private static BigInteger[] add(BigInteger[] p, BigInteger[] q) {
        BigInteger a = p[1].subtract(p[0]).multiply(q[1].subtract(q[0])).mod(P);
        BigInteger b = p[1].add(p[0]).multiply(q[1].add(q[0])).mod(P);
        BigInteger c = p[3].multiply(D2).multiply(q[3]).mod(P);
        BigInteger d = p[2].shiftLeft(1).multiply(q[2]).mod(P);
        BigInteger e = b.subtract(a), f = d.subtract(c), g = d.add(c), h = b.add(a);
        return new BigInteger[]{e.multiply(f).mod(P), g.multiply(h).mod(P), f.multiply(g).mod(P), e.multiply(h).mod(P)};
    }

    private static BigInteger[] mul(BigInteger s, BigInteger[] p) {
        BigInteger[] q = IDENTITY;
        for (int i = s.bitLength() - 1; i >= 0; i--) {
            q = add(q, q);
            if (s.testBit(i)) q = add(q, p);
        }
        return q;
    }

    private static boolean equal(BigInteger[] p, BigInteger[] q) {
        return p[0].multiply(q[2]).subtract(q[0].multiply(p[2])).mod(P).signum() == 0
                && p[1].multiply(q[2]).subtract(q[1].multiply(p[2])).mod(P).signum() == 0;
    }

    private static boolean smallOrder(BigInteger[] p) {
        return equal(mul(BigInteger.valueOf(8), p), IDENTITY);
    }
}
