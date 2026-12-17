package dev.rhizome.manager.support;

import java.net.ConnectException;
import java.net.NoRouteToHostException;
import java.net.SocketException;
import java.net.UnknownHostException;

/**
 * Whether a failed HTTPS request never reached the server (DNS or connect failure), as opposed
 * to an HTTP status, a TLS problem or bad content. Only then can a blocked network be the
 * reason (docs/MANAGER.md "Blocked network access"). Pure Java, host-tested (NetErrorsTest).
 */
public final class NetErrors {
    private NetErrors() {}

    /**
     * A read that ended because no answer came in time. java.net throws SocketTimeoutException;
     * Android's LocalSocket throws a plain IOException with EAGAIN's text ("Try again").
     */
    public static boolean readTimeout(Throwable e) {
        int depth = 0;
        for (Throwable t = e; t != null && depth < 10; t = t.getCause(), depth++) {
            if (t instanceof java.net.SocketTimeoutException) return true;
            String m = t.getMessage();
            if (t instanceof java.io.IOException && m != null && (m.equals("Try again") || m.contains("EAGAIN"))) return true;
        }
        return false;
    }

    public static boolean connectFailure(Throwable e) {
        int depth = 0;
        for (Throwable t = e; t != null && depth < 10; t = t.getCause(), depth++) {
            if (t instanceof UnknownHostException || t instanceof ConnectException || t instanceof NoRouteToHostException) return true;
            // A firewall chain makes connect() fail with EPERM ("Operation not permitted") or EACCES.
            String m = t.getMessage();
            if (t instanceof SocketException && m != null && (m.contains("EPERM") || m.contains("EACCES") || m.contains("not permitted"))) return true;
        }
        return false;
    }
}
