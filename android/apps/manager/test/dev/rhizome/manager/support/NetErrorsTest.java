package dev.rhizome.manager.support;

import java.io.IOException;
import java.net.ConnectException;
import java.net.SocketException;
import java.net.SocketTimeoutException;
import java.net.UnknownHostException;

import javax.net.ssl.SSLHandshakeException;

import dev.rhizome.manager.store.StoreException;

/** Host test (plain java, run by scripts/build_apks.py) for NetErrors.connectFailure. */
public final class NetErrorsTest {
    private static int checks;

    private static void check(boolean ok, String what) {
        checks++;
        if (!ok) throw new AssertionError(what);
    }

    public static void main(String[] args) {
        // What the owner's phone showed with the ROM's per-app network switch off.
        UnknownHostException dns = new UnknownHostException("Unable to resolve host \"api.github.com\": No address associated with hostname");
        check(NetErrors.connectFailure(dns), "DNS failure");
        // Fetch wraps IOExceptions in a StoreException with the cause kept.
        check(NetErrors.connectFailure(new StoreException("Network error for https://api.github.com/x: " + dns.getMessage(), dns)), "wrapped DNS failure");
        check(NetErrors.connectFailure(new ConnectException("failed to connect to /1.2.3.4 (port 443)")), "connect refused");
        check(NetErrors.connectFailure(new SocketException("socket failed: EPERM (Operation not permitted)")), "firewall EPERM");
        check(NetErrors.connectFailure(new IOException("x", new SocketException("connect failed: EACCES (Permission denied)"))), "nested EACCES");
        // Not a blocked network.
        check(!NetErrors.connectFailure(new StoreException("HTTP 404 for https://x")), "HTTP status");
        check(!NetErrors.connectFailure(new SSLHandshakeException("bad certificate")), "TLS");
        check(!NetErrors.connectFailure(new SocketTimeoutException("Read timed out")), "read timeout");
        check(!NetErrors.connectFailure(new SocketException("Connection reset")), "reset");
        check(!NetErrors.connectFailure(null), "null");
        System.out.println("NetErrorsTest: " + checks + " checks passed");
    }
}
