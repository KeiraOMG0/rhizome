package dev.rhizome.shizuku;

import android.os.IBinder;

import dev.rhizome.shizuku.core.Codes;

/**
 * One-shot helper run by the daemon (as root) after Rhizome's Shizuku servers stopped while the
 * Shizuku app's server runs (docs/SHIZUKU.md "Coexistence"):
 * <pre>
 * CLASSPATH=bin/shizuku-server.jar app_process /system/bin dev.rhizome.shizuku.Main handover &lt;pkg&gt;:&lt;uid&gt; …
 * </pre>
 * A Shizuku client keeps the binder it holds and ignores sendBinder while that binder lives; the
 * Shizuku app's server only sends its binder when an app starts. So apps that used Rhizome would
 * stay without a server until they restart. Now that Rhizome's binder is dead, this takes the
 * binder the Shizuku app holds (its own ShizukuProvider answers getBinder) and gives it to each
 * app with sendBinder, as the Shizuku app's server would. Nothing is granted by this: that
 * server applies its own permissions.
 */
final class Handover {
    private Handover() {}

    static int run(String[] apps) throws InterruptedException {
        IBinder real = null;
        Throwable last = null;
        for (int i = 0; i < 10 && real == null; i++) {
            try {
                real = Hidden.providerBinder(Codes.SHIZUKU_MANAGER_PACKAGE, 0);
            } catch (Throwable t) {
                last = t;
            }
            if (real == null) Thread.sleep(500);
        }
        if (real == null) {
            System.err.println("the Shizuku app holds no live server binder" + (last == null ? "" : " (" + last + ")") + "; these apps reattach when restarted: " + String.join(" ", apps));
            return 1;
        }
        int failed = 0;
        for (String a : apps) {
            int colon = a.lastIndexOf(':');
            if (colon <= 0) continue;
            String pkg = a.substring(0, colon);
            int uid;
            try {
                uid = Integer.parseInt(a.substring(colon + 1));
            } catch (NumberFormatException e) {
                continue;
            }
            if (Codes.SHIZUKU_MANAGER_PACKAGE.equals(pkg)) continue;
            try {
                Hidden.sendBinder(pkg, uid / Hidden.PER_USER_RANGE, real);
                System.err.println(pkg + " now has the Shizuku app's binder");
            } catch (Throwable t) {
                failed++;
                System.err.println(pkg + ": " + t + " (it reattaches when restarted)");
            }
        }
        return failed == 0 ? 0 : 1;
    }
}
