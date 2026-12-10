package dev.rhizome.manager;

import java.io.File;
import java.io.FileInputStream;
import java.io.InputStream;

import android.net.Uri;
import android.widget.CheckBox;

/**
 * App actions shared by the Apps and Processes screens. Each one is confirmed first and runs in
 * its own session that asks for the dangerous capability it needs (the daemon decides).
 */
final class Apps {
    /** Packages the manager refuses to act on itself (the daemon refuses its own critical list). */
    static boolean isSelf(MainActivity a, String pkg) {
        return pkg.equals(a.getPackageName());
    }

    private static boolean refuseSelf(MainActivity a, String pkg, String what) {
        if (!isSelf(a, pkg)) return false;
        Ui.info(a, "Not possible", "The manager cannot " + what + " itself. Use Android's Settings or your root manager.");
        return true;
    }

    static void forceStop(MainActivity a, String pkg, Runnable after) {
        forceStop(a, pkg, 0, after);
    }

    /** apps.stop for Android user {@code user} (0 = the main user). */
    static void forceStop(MainActivity a, String pkg, int user, Runnable after) {
        if (user == 0 && refuseSelf(a, pkg, "force-stop")) return;
        Ui.confirm(a, "Force stop?", "Force stop " + Daemon.label(a, pkg) + " (" + pkg + ")" + (user == 0 ? "" : " for user " + user)
                        + "? It may lose unsaved data.",
                "Force stop", true, () -> a.job(Daemon.caps("process.control"), Daemon.TIMEOUT_MS,
                        c -> Daemon.appStop(c, pkg, user), (h, r) -> {
                            Ui.toast(a, "Stopped " + pkg);
                            after.run();
                        }, e -> Ui.error(a, "Not stopped", e)));
    }

    static void setEnabled(MainActivity a, String pkg, boolean enable, Runnable after) {
        if (!enable && refuseSelf(a, pkg, "disable")) return;
        String verb = enable ? "Enable" : "Disable";
        Ui.confirm(a, verb + " app?", verb + " " + Daemon.label(a, pkg) + " (" + pkg + ")?"
                        + (enable ? "" : "\n\nIt disappears from the launcher and cannot run until it is enabled again."),
                verb, !enable, () -> a.job(Daemon.caps("packages.manage"), Daemon.SLOW_MS,
                        c -> Daemon.appSetEnabled(c, pkg, enable), (h, r) -> {
                            Ui.toast(a, pkg + (enable ? " enabled" : " disabled"));
                            after.run();
                        }, e -> Ui.error(a, verb + " failed", e)));
    }

    static void uninstall(MainActivity a, String pkg, Runnable after) {
        if (refuseSelf(a, pkg, "uninstall")) return;
        CheckBox keep = Ui.check(a, "Keep the app's data and cache", false);
        Ui.confirm(a, "Uninstall?", "Uninstall " + Daemon.label(a, pkg) + " (" + pkg + ")? This cannot be undone.",
                keep, "Uninstall", true, () -> {
                    boolean k = keep.isChecked();
                    Ui.Progress p = new Ui.Progress(a, "Uninstalling", null);
                    p.update("Uninstalling " + pkg + "…", 0, 0);
                    a.job(Daemon.caps("packages.manage"), Daemon.SLOW_MS, c -> Daemon.appUninstall(c, pkg, k), (h, r) -> {
                        p.dismiss();
                        Ui.toast(a, "Uninstalled " + pkg);
                        after.run();
                    }, e -> {
                        p.dismiss();
                        Ui.error(a, "Not uninstalled", e);
                    });
                });
    }

    static void permission(MainActivity a, String pkg, String perm, boolean grant, Runnable after) {
        String verb = grant ? "Grant" : "Revoke";
        Ui.confirm(a, verb + " permission?", verb + " " + perm + (grant ? " to " : " from ") + pkg + "?",
                verb, !grant, () -> a.job(Daemon.caps("packages.manage"), Daemon.TIMEOUT_MS,
                        c -> Daemon.appPermission(c, pkg, perm, grant), (h, r) -> {
                            Ui.toast(a, verb + (grant ? "ed " : "d ") + perm.substring(perm.lastIndexOf('.') + 1));
                            after.run();
                        }, e -> Ui.error(a, verb + " failed", e)));
    }

    /** Pick an APK (Storage Access Framework), confirm, upload with fs.push, install with apps.install. */
    static void install(MainActivity a, Runnable after) {
        a.openDocument(new String[]{"application/vnd.android.package-archive", "application/octet-stream"}, uri -> confirmInstall(a, uri, after));
    }

    private static void confirmInstall(MainActivity a, Uri uri, Runnable after) {
        String name = Files.displayName(a, uri, "app.apk");
        CheckBox downgrade = Ui.check(a, "Allow downgrade (install an older version over a newer one)", false);
        Ui.confirm(a, "Install APK?", "Install " + name + " as root, without Android's install prompt? Only install apps you trust.",
                downgrade, "Install", true, () -> {
                    boolean dg = downgrade.isChecked();
                    Daemon.Job[] job = new Daemon.Job[1];
                    Ui.Progress p = new Ui.Progress(a, "Installing " + name, () -> job[0].cancel());
                    p.update("Reading the APK…", 0, 0);
                    job[0] = a.job(Daemon.caps("packages.manage", "files.write"), 360_000, c -> {
                        File f = Files.copyToCache(a, uri, name);
                        try (InputStream in = new FileInputStream(f)) {
                            long size = f.length();
                            return Daemon.installApk(c, in, size, dg, sent -> Daemon.post(() -> {
                                if (sent >= size) p.update("Installing (dexopt may take a while)…", 0, 0);
                                else p.update("Uploading " + Ui.bytes(sent) + " of " + Ui.bytes(size), sent, size);
                            }));
                        } finally {
                            if (!f.delete()) f.deleteOnExit();
                        }
                    }, (h, r) -> {
                        p.dismiss();
                        Ui.info(a, "Installed", (r.getPackage().isEmpty() ? name : r.getPackage())
                                + (r.getMessage().isEmpty() ? "" : "\n" + r.getMessage()));
                        after.run();
                    }, e -> {
                        p.dismiss();
                        Ui.error(a, "Not installed", e);
                    });
                });
    }

    private Apps() {}
}
