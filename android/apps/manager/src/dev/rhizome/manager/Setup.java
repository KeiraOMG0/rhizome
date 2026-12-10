package dev.rhizome.manager;

import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.system.ErrnoException;
import android.system.OsConstants;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.TextView;

import java.io.File;
import java.io.IOException;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

import dev.rhizome.client.DaemonClient;
import dev.rhizome.proto.Protocol.HelloResponse;

/**
 * First-run / module-missing flow (docs/ONBOARDING.md): works out why the manager cannot use
 * the daemon and shows what to do instead of a bare error. Shown on Home when the daemon is
 * not reachable and in More › Setup &amp; bug report.
 *
 * The manager has no root of its own, so it never flashes anything: it gets the module zip to
 * the user (bundled copy saved with the system file picker, or handed to a root manager app
 * that installs zips, or the GitHub releases page) and explains the steps.
 */
final class Setup {
    private Setup() {}

    static final String RELEASES = "https://github.com/KeiraOMG0/rhizome/releases/latest";
    static final String ISSUES = "https://github.com/KeiraOMG0/rhizome/issues/new/choose";

    enum State {
        /** Connected, same version. */
        OK,
        /** Connected, but the module's daemon is another version than this app. */
        VERSION_MISMATCH,
        /** No socket and no root manager app or su found. */
        NO_ROOT,
        /** No socket: module not installed, disabled, or flashed but not rebooted yet. */
        NO_MODULE,
        /** The socket exists but nothing answers (daemon stopped, crashed or kill switch). */
        NOT_RUNNING,
        /** Connecting was refused by the system (SELinux rule not loaded, Magisk/APatch). */
        BLOCKED,
        /** The daemon refused this app (module and manager from different builds/keys). */
        UNTRUSTED,
        /** Different protocol versions. */
        PROTOCOL,
        /** Anything else (timeout, transport error...). */
        OTHER,
    }

    static final class Diagnosis {
        final State state;
        final HelloResponse hello;
        final Exception error;
        final List<RootApps.App> rootApps;
        final String managerVersion;

        Diagnosis(State state, HelloResponse hello, Exception error, List<RootApps.App> rootApps, String managerVersion) {
            this.state = state;
            this.hello = hello;
            this.error = error;
            this.rootApps = rootApps;
            this.managerVersion = managerVersion;
        }
    }

    private static final ExecutorService BG = Executors.newSingleThreadExecutor();

    /** Runs {@code work} off the UI thread (file copies, report building). */
    static void background(Runnable work) {
        BG.execute(work);
    }

    /** This app's versionName (falls back to the built-in version). */
    static String managerVersion(Context ctx) {
        try {
            String v = ctx.getPackageManager().getPackageInfo(ctx.getPackageName(), 0).versionName;
            return v != null ? v : Daemon.VERSION;
        } catch (Exception e) {
            return Daemon.VERSION;
        }
    }

    /** The errno behind a failed socket connect (0 = unknown). */
    static int errno(Throwable e) {
        for (Throwable t = e; t != null; t = t.getCause()) {
            if (t instanceof ErrnoException) return ((ErrnoException) t).errno;
        }
        String m = String.valueOf(e.getMessage());
        if (m.contains("No such file")) return OsConstants.ENOENT;
        if (m.contains("Connection refused")) return OsConstants.ECONNREFUSED;
        if (m.contains("Permission denied")) return OsConstants.EACCES;
        return 0;
    }

    /** {@code hello} after a successful handshake, else the exception of the failed one. */
    static Diagnosis diagnose(Context ctx, HelloResponse hello, Exception e) {
        List<RootApps.App> apps = RootApps.installed(ctx);
        String mv = managerVersion(ctx);
        State s;
        if (hello != null) {
            s = BundledModule.strip(hello.getDaemonVersion()).equals(BundledModule.strip(mv)) ? State.OK : State.VERSION_MISMATCH;
        } else if (e instanceof DaemonClient.DaemonException) {
            DaemonClient.DaemonException d = (DaemonClient.DaemonException) e;
            if ("PROTOCOL_VERSION_MISMATCH".equals(d.code)) s = State.PROTOCOL;
            else if ("PERMISSION_DENIED".equals(d.code) && ("handshake".equals(d.operation) || d.operation.isEmpty())) s = State.UNTRUSTED;
            else s = State.OTHER;
        } else if (e instanceof IOException) {
            int err = errno(e);
            if (err == OsConstants.ENOENT) s = apps.isEmpty() && !RootApps.suVisible() ? State.NO_ROOT : State.NO_MODULE;
            else if (err == OsConstants.ECONNREFUSED) s = State.NOT_RUNNING;
            else if (err == OsConstants.EACCES || err == OsConstants.EPERM) s = State.BLOCKED;
            else s = State.OTHER;
        } else {
            s = State.OTHER;
        }
        return new Diagnosis(s, hello, e, apps, mv);
    }

    static String title(Diagnosis d) {
        switch (d.state) {
            case OK:
                return "Rhizome is set up";
            case VERSION_MISMATCH:
                return "Manager and module versions differ";
            case NO_ROOT:
                return "No root manager found";
            case NO_MODULE:
                return "The Rhizome module is not running";
            case NOT_RUNNING:
                return "The Rhizome daemon is not running";
            case BLOCKED:
                return "Android blocks the connection to the daemon";
            case UNTRUSTED:
                return "The module does not trust this app";
            case PROTOCOL:
                return "The manager and the module cannot talk to each other";
            default:
                return "Cannot use the Rhizome daemon";
        }
    }

    static String explanation(Diagnosis d) {
        String daemonV = d.hello != null ? d.hello.getDaemonVersion() : "";
        switch (d.state) {
            case OK:
                return "Manager " + d.managerVersion + " is connected to daemon " + daemonV + ".";
            case VERSION_MISMATCH:
                return "This app is " + d.managerVersion + ", the module's daemon is " + daemonV + ". Flash the module "
                        + "that matches this app (below) and reboot, or install the manager that matches the module.";
            case NO_ROOT:
                return "Rhizome does not root your phone: it runs on top of KernelSU, Magisk or APatch. Root the phone "
                        + "with one of them first, then install the Rhizome module with it.\n\n"
                        + "Using a root manager under a hidden or renamed package? Then ignore this and follow the steps.";
            case NO_MODULE:
                return "This app is only the front-end. The work is done by the Rhizome daemon, which comes in a module "
                        + "zip that you flash with your root manager. Either it is not installed or enabled yet, or it "
                        + "was just flashed and the phone has not been rebooted.";
            case NOT_RUNNING:
                return "The module is installed but its daemon does not answer: it stopped, crashed, or was switched "
                        + "off (module disabled, kill switch, reboot-loop guard). Reboot once. If it stays like this, "
                        + "share a bug report; from a computer `rhizome report` also includes the daemon's logs.";
            case BLOCKED:
                return "The daemon runs, but SELinux refused the connection. On Magisk and APatch the module's "
                        + "sepolicy.rule is loaded at boot: reboot once after installing. If it persists, share a "
                        + "bug report (docs/PROVIDERS.md).";
            case UNTRUSTED:
                return "The daemon only trusts the manager signed with the key its module was built for. Install "
                        + "the module from the same release as this app (the bundled zip below is exactly that), "
                        + "then reboot.\n\n" + Daemon.explain(d.error);
            case PROTOCOL:
                return Daemon.explain(d.error) + "\n\nFlash the module that matches this app (below) and reboot.";
            default:
                return d.error != null ? Daemon.explain(d.error) : "";
        }
    }

    static boolean needsModule(Diagnosis d) {
        return d.state != State.OK && d.state != State.NOT_RUNNING && d.state != State.BLOCKED && d.state != State.OTHER;
    }

    /** Renders the diagnosis and the actions into {@code into}. */
    static void render(MainActivity a, LinearLayout into, Diagnosis d, Runnable retry) {
        boolean ok = d.state == State.OK;
        into.addView(Ui.colored(a, "●  " + title(d), 18, ok ? Ui.GREEN : d.state == State.VERSION_MISMATCH ? Ui.AMBER : Ui.RED));
        TextView ex = Ui.text(a, explanation(d), 14);
        ex.setTextIsSelectable(true);
        ex.setPadding(0, Ui.dp(a, 6), 0, Ui.dp(a, 12));
        into.addView(ex);

        if (!ok) {
            LinearLayout steps = Ui.card(a, "Steps");
            String rootName = d.rootApps.isEmpty() ? "your root manager (KernelSU, Magisk or APatch)" : d.rootApps.get(0).name;
            int n = 1;
            if (d.state == State.NO_ROOT) {
                steps.addView(Ui.text(a, (n++) + ". Root the phone with KernelSU, Magisk or APatch.", 14));
            }
            if (needsModule(d)) {
                steps.addView(Ui.text(a, (n++) + ". Get the Rhizome module zip for this app (" + d.managerVersion + "): save it below, or download it from GitHub.", 14));
                steps.addView(Ui.text(a, (n++) + ". Flash it in " + rootName + ": Modules › Install (from storage) › pick the zip.", 14));
                steps.addView(Ui.text(a, (n++) + ". Reboot the phone, then open this app again.", 14));
            } else {
                steps.addView(Ui.text(a, (n++) + ". Check that the Rhizome module is enabled in " + rootName + ".", 14));
                steps.addView(Ui.text(a, (n++) + ". Reboot the phone, then open this app again.", 14));
                steps.addView(Ui.text(a, (n++) + ". Still not working? Share a bug report (below).", 14));
            }
            into.addView(steps);
        }

        if (d.state == State.NO_ROOT) {
            LinearLayout nr = Ui.card(a, "No root?");
            nr.addView(Ui.muted(a, "Without root, Rhizome can still run as shell (adb level) for the read-only "
                    + "features and app management, started through Shizuku or from a computer.", 13));
            Button go = Ui.button(a, "No-root mode");
            go.setOnClickListener(v -> a.openMore(MoreTab.NOROOT));
            nr.addView(go, Ui.wrap());
            into.addView(nr);
        }
        moduleCard(a, into, d);
        rootAppsCard(a, into, d);

        LinearLayout help = Ui.card(a, "Help");
        Button report = Ui.button(a, "Share bug report");
        report.setOnClickListener(v -> BugReport.start(a));
        help.addView(report, Ui.wrap());
        help.addView(Ui.muted(a, "Builds a text report (device, root provider, versions, capabilities, recent logs) "
                + "with Wi-Fi names, addresses, accounts and serial numbers removed. You see it before you share it.", 13));
        Button issues = Ui.flat(a, "Open GitHub issues");
        issues.setOnClickListener(v -> openUrl(a, ISSUES));
        help.addView(issues, Ui.wrap());
        into.addView(help);

        if (retry != null) {
            Button b = Ui.button(a, ok ? "Refresh" : "Retry");
            b.setOnClickListener(v -> retry.run());
            into.addView(b, Ui.wrap());
        }
    }

    private static void moduleCard(MainActivity a, LinearLayout into, Diagnosis d) {
        LinearLayout c = Ui.card(a, "Module zip");
        BundledModule bm = BundledModule.load(a);
        if (bm != null && bm.matches(d.managerVersion)) {
            c.addView(Ui.text(a, "This app carries the matching module: " + bm.fileName() + " (" + Ui.bytes(bm.size) + ").", 14));
            if (!bm.supportedHere()) {
                c.addView(Ui.colored(a, "It is built for " + bm.abi + "; this phone is " + String.join(", ", android.os.Build.SUPPORTED_ABIS)
                        + ". The module install will refuse it.", 13, Ui.AMBER));
            }
            for (RootApps.App app : d.rootApps) {
                // Offer a direct hand-over only to apps that declare they take zips (checked with a dummy Uri).
                if (RootApps.installIntent(a, app, ShareProvider.uri(new File(bm.fileName()))) == null) continue;
                Button b = Ui.button(a, "Install with " + app.name);
                b.setOnClickListener(v -> installWith(a, bm, app));
                c.addView(b, Ui.wrap());
            }
            Button save = Ui.button(a, "Save module zip…");
            save.setOnClickListener(v -> save(a, bm, d));
            c.addView(save, Ui.wrap());
            c.addView(Ui.muted(a, "Saves the zip where you choose (e.g. Downloads). Then flash it in your root manager and reboot. "
                    + "This app cannot flash it itself: it has no root until the module runs.", 13));
        } else {
            c.addView(Ui.text(a, "Download rhizome-module-v" + BundledModule.strip(d.managerVersion) + ".zip from the release that matches this app.", 14));
        }
        Button gh = Ui.flat(a, "Open GitHub releases");
        gh.setOnClickListener(v -> openUrl(a, RELEASES));
        c.addView(gh, Ui.wrap());
        into.addView(c);
    }

    private static void rootAppsCard(MainActivity a, LinearLayout into, Diagnosis d) {
        LinearLayout c = Ui.card(a, "Root manager");
        if (d.rootApps.isEmpty()) {
            c.addView(Ui.text(a, "No KernelSU, Magisk or APatch app found"
                    + (RootApps.suVisible() ? " (but a su binary is visible: maybe a hidden root manager)." : "."), 14));
        }
        for (RootApps.App app : d.rootApps) {
            LinearLayout r = Ui.horizontal(a);
            r.addView(Ui.text(a, app.name + (app.version.isEmpty() ? "" : " " + app.version), 14), Ui.weight(1f));
            Button open = Ui.flat(a, "Open");
            open.setOnClickListener(v -> {
                Intent i = RootApps.openIntent(a, app);
                if (i == null) {
                    Ui.toast(a, "Cannot open " + app.name);
                    return;
                }
                try {
                    a.startActivity(i);
                } catch (ActivityNotFoundException | SecurityException e) {
                    Ui.toast(a, "Cannot open " + app.name);
                }
            });
            r.addView(open, Ui.wrap());
            c.addView(r);
        }
        if (d.hello != null) {
            String variant = d.hello.getRootProviderVariant();
            c.addView(Ui.muted(a, "The daemon reports: " + Ui.provider(d.hello) + (variant.isEmpty() ? "" : " (" + variant + ")"), 13));
        }
        into.addView(c);
    }

    private static void save(MainActivity a, BundledModule bm, Diagnosis d) {
        a.createDocument("application/zip", bm.fileName(), uri -> background(() -> {
            try {
                bm.saveTo(a, uri);
                Daemon.post(() -> {
                    String where = d.rootApps.isEmpty() ? "your root manager" : d.rootApps.get(0).name;
                    Ui.info(a, "Module saved", "Saved " + bm.fileName() + ".\n\nNow open " + where
                            + ", go to Modules › Install (from storage), pick this file, and reboot when it is done.");
                });
            } catch (IOException | RuntimeException e) {
                Daemon.post(() -> Ui.info(a, "Could not save the module", String.valueOf(e.getMessage())));
            }
        }));
    }

    private static void installWith(MainActivity a, BundledModule bm, RootApps.App app) {
        background(() -> {
            try {
                File f = bm.shareCopy(a);
                Daemon.post(() -> {
                    if (Ui.gone(a)) return;
                    Intent i = RootApps.installIntent(a, app, ShareProvider.uri(f));
                    if (i == null) {
                        Ui.toast(a, app.name + " does not take zip files; use Save module zip");
                        return;
                    }
                    try {
                        a.startActivity(i);
                        Ui.toast(a, "Confirm the install in " + app.name + ", then reboot");
                    } catch (ActivityNotFoundException | SecurityException e) {
                        Ui.toast(a, "Cannot open " + app.name + "; use Save module zip");
                    }
                });
            } catch (IOException | RuntimeException e) {
                Daemon.post(() -> Ui.info(a, "Could not prepare the module", String.valueOf(e.getMessage())));
            }
        });
    }

    /** Opens a web page in the browser (ACTION_VIEW: no permission needed); copies it if none. */
    static void openUrl(MainActivity a, String url) {
        try {
            a.startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
        } catch (ActivityNotFoundException e) {
            Ui.copy(a, url);
        }
    }
}
