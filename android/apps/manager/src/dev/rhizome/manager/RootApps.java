package dev.rhizome.manager;

import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.net.Uri;

import java.io.File;
import java.util.ArrayList;
import java.util.List;

/**
 * Root manager apps (KernelSU, KernelSU Next, Magisk, APatch and common forks) installed on
 * this phone, and how to hand them the module zip (docs/ONBOARDING.md "Root manager apps").
 *
 * <ul>
 * <li>KernelSU, KernelSU Next and APatch declare {@code ACTION_VIEW} for {@code content:} zips
 *     on their main activity, which opens their own module install screen (the user confirms
 *     there). We only offer it when {@link #installIntent} resolves for that package.</li>
 * <li>Magisk has no zip intent; its main activity opens a tab from the {@code section} extra
 *     ({@code "modules"}). Other apps are just launched.</li>
 * </ul>
 * A root manager hidden under a random package name (Magisk's "Hide the Magisk app") is not
 * found; the setup screen says so. The list is kept in sync with {@code ROOT_APPS} in
 * crates/cli/src/report.rs.
 */
final class RootApps {
    private RootApps() {}

    /** {package, display name, family}. */
    static final String[][] KNOWN = {
            {"me.weishu.kernelsu", "KernelSU", "kernelsu"},
            {"com.rifsxd.ksunext", "KernelSU Next", "kernelsu"},
            {"com.sukisu.nova", "SukiSU", "kernelsu"},
            {"com.sukisu.ultra", "SukiSU Ultra", "kernelsu"},
            {"com.topjohnwu.magisk", "Magisk", "magisk"},
            {"io.github.vvb2060.magisk", "Magisk Alpha", "magisk"},
            {"io.github.huskydg.magisk", "Kitsune Mask", "magisk"},
            {"me.bmax.apatch", "APatch", "apatch"},
    };

    static final class App {
        final String pkg;
        final String name;
        final String family;
        final String version;

        App(String pkg, String name, String family, String version) {
            this.pkg = pkg;
            this.name = name;
            this.family = family;
            this.version = version == null ? "" : version;
        }

        @Override
        public String toString() {
            return name + (version.isEmpty() ? "" : " " + version) + " (" + pkg + ")";
        }
    }

    /** The known root manager apps that are installed (QUERY_ALL_PACKAGES makes them visible). */
    static List<App> installed(Context ctx) {
        List<App> l = new ArrayList<>();
        PackageManager pm = ctx.getPackageManager();
        for (String[] k : KNOWN) {
            try {
                PackageInfo pi = pm.getPackageInfo(k[0], 0);
                l.add(new App(k[0], k[1], k[2], pi.versionName));
            } catch (PackageManager.NameNotFoundException ignored) {
                // not installed
            }
        }
        return l;
    }

    /** A {@code su} binary visible to apps (Magisk mounts one; KernelSU's is invisible to us). */
    static boolean suVisible() {
        for (String p : new String[]{"/system/bin/su", "/system/xbin/su", "/sbin/su", "/debug_ramdisk/su"}) {
            try {
                if (new File(p).exists()) return true;
            } catch (SecurityException ignored) {
                // not visible
            }
        }
        return false;
    }

    /**
     * {@code ACTION_VIEW} of the module zip ({@code content:} Uri from {@link ShareProvider}) for
     * {@code app}, with read access to that one Uri; null when the app does not take zips.
     */
    static Intent installIntent(Context ctx, App app, Uri zip) {
        Intent i = new Intent(Intent.ACTION_VIEW);
        i.setDataAndType(zip, "application/zip");
        i.setPackage(app.pkg);
        i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        return i.resolveActivity(ctx.getPackageManager()) != null ? i : null;
    }

    /** Opens the app, on its Modules tab where it has a documented way (Magisk). */
    static Intent openIntent(Context ctx, App app) {
        Intent i = ctx.getPackageManager().getLaunchIntentForPackage(app.pkg);
        if (i == null) return null;
        if ("magisk".equals(app.family)) i.putExtra("section", "modules"); // Magisk Const.Key.OPEN_SECTION / Nav.MODULES
        return i;
    }
}
