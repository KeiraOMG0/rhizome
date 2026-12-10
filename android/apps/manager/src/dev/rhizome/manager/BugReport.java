package dev.rhizome.manager;

import android.app.AlertDialog;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.widget.ScrollView;
import android.widget.TextView;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;

import dev.rhizome.client.DaemonClient;
import dev.rhizome.manager.support.ReportText;
import dev.rhizome.proto.Protocol.CapabilityInfo;
import dev.rhizome.proto.Protocol.CapabilityList;
import dev.rhizome.proto.Protocol.HelloResponse;
import dev.rhizome.proto.Protocol.ManagerAdvanced;
import dev.rhizome.proto.Protocol.ModuleInfo;
import dev.rhizome.proto.Protocol.ModuleList;

/**
 * "Share bug report" (docs/ONBOARDING.md "Bug report"): the same redacted text report as
 * {@code rhizome report}, built on the phone. With the daemon: its handshake facts,
 * capabilities, modules and the ends of its daemon / crash / supervisor / helper logs (logs.read,
 * which the manager holds). Without it: what the app itself can see (device, root manager apps,
 * why the connection failed, this app's own logcat).
 *
 * The report is written to cache/share/ and shown first; Share sends it as an attachment
 * through {@link ShareProvider} (read access to that one file for the chosen app), Save writes
 * a copy where the user picks.
 */
final class BugReport {
    private BugReport() {}

    /** (logs.read name, file, characters kept): the same as crates/cli/src/report.rs. */
    private static final Object[][] LOGS = {
            {"crash", "crash.log", 64 * 1024},
            {"supervisor", "supervisor.log", 32 * 1024},
            {"daemon", "daemon.log", 96 * 1024},
            {"helper", "helper.log", 32 * 1024},
    };

    static void start(MainActivity a) {
        Ui.Progress p = new Ui.Progress(a, "Bug report", null);
        p.update("Collecting…", 0, 0);
        Setup.background(() -> {
            try {
                String text = build(a);
                File f = write(a, text);
                Daemon.post(() -> {
                    p.dismiss();
                    show(a, f, text);
                });
            } catch (IOException | RuntimeException e) {
                Daemon.post(() -> {
                    p.dismiss();
                    Ui.info(a, "Could not build the report", String.valueOf(e));
                });
            }
        });
    }

    static String err(Exception e) {
        if (e instanceof DaemonClient.DaemonException) {
            DaemonClient.DaemonException d = (DaemonClient.DaemonException) e;
            return d.code + ": " + d.reason;
        }
        return e.getClass().getSimpleName() + ": " + e.getMessage();
    }

    /** Builds the report (runs off the UI thread; connects to the daemon if it can, so the
     * state is diagnosed afresh). */
    static String build(Context ctx) {
        String mv = Setup.managerVersion(ctx);
        ReportText r = new ReportText("Rhizome manager " + mv + " (Android app)", System.currentTimeMillis());
        DaemonClient c = null;
        Setup.Diagnosis d;
        try {
            c = DaemonClient.connect("Rhizome manager", Daemon.VERSION, Daemon.CAPS, 20_000);
            d = Setup.diagnose(ctx, c.hello(), null);
        } catch (Exception e) {
            d = Setup.diagnose(ctx, null, e);
        }
        try {
            r.section("Summary");
            r.kv("State", d.state.name().toLowerCase(java.util.Locale.ROOT).replace('_', ' ') + " (" + Setup.title(d) + ")");
            if (d.error != null) r.kv("Error", err(d.error));
            if (d.state == Setup.State.VERSION_MISMATCH) {
                r.kv("Note", "manager " + mv + " and daemon " + d.hello.getDaemonVersion() + " are different versions");
            }

            r.section("Device");
            r.kv("Manufacturer", Build.MANUFACTURER);
            r.kv("Model", Build.MODEL);
            r.kv("Device", Build.DEVICE);
            r.kv("Android", Build.VERSION.RELEASE);
            r.kv("API", String.valueOf(Build.VERSION.SDK_INT));
            r.kv("ABI", Build.SUPPORTED_ABIS.length > 0 ? Build.SUPPORTED_ABIS[0] : "");
            r.kv("ABI list", String.join(",", Build.SUPPORTED_ABIS));
            r.kv("Build", Build.FINGERPRINT);
            r.kv("Security patch", Build.VERSION.SECURITY_PATCH);
            r.kv("Kernel", System.getProperty("os.version", ""));

            r.section("Root");
            HelloResponse h = d.hello;
            if (h != null) {
                r.kv("Provider (daemon)", Ui.provider(h));
                r.kv("Provider version", h.getRootProviderVariant());
                r.kv("SELinux (daemon)", Ui.selinux(h));
                r.kv("Verified boot", h.getVerifiedBoot());
            }
            StringBuilder apps = new StringBuilder();
            for (RootApps.App app : d.rootApps) apps.append(apps.length() > 0 ? ", " : "").append(app);
            r.kv("Root manager apps", apps.length() == 0 ? "none found" : apps.toString());
            r.kv("su visible to apps", RootApps.suVisible() ? "yes" : "no");

            r.section("Rhizome");
            r.kv("Manager app", mv);
            BundledModule bm = BundledModule.load(ctx);
            r.kv("Bundled module", bm == null ? "none" : bm.fileName() + " (" + bm.abi + ")");
            if (h != null) {
                r.kv("Daemon", h.getDaemonName() + " " + h.getDaemonVersion());
                r.kv("Protocol", String.valueOf(h.getProtocolVersion()));
                r.kv("Daemon root", h.getRoot() ? "yes" : "no");
                r.kv("Architecture", h.getArchitecture());
                r.kv("Peer class", h.getPeerClass());
                try {
                    ManagerAdvanced m = Daemon.advancedGet(c);
                    r.kv("Manager advanced mode", m == null ? "unsupported" : m.getEnabled() ? "on (" + String.join(", ", m.getCapabilitiesList()) + ")" : "off");
                } catch (Exception e) {
                    r.kv("Manager advanced mode", err(e));
                }

                r.section("Capabilities");
                try {
                    CapabilityList l = Daemon.describe(c);
                    if (l == null) r.kv("Error", "the daemon is too old for capabilities.describe");
                    else for (CapabilityInfo ci : l.getCapabilitiesList()) {
                        r.line(ci.getName() + " [" + (ci.getDetected() ? "detected" : "not detected") + ", " + ci.getTier()
                                + (ci.getDangerous() ? ", dangerous" : "") + "]" + (ci.getReason().isEmpty() ? "" : ": " + ci.getReason()));
                    }
                } catch (Exception e) {
                    r.kv("Error", err(e));
                }

                r.section("Modules");
                try {
                    ModuleList l = Daemon.modules(c);
                    if (l.getModulesCount() == 0) r.line("none");
                    for (ModuleInfo m : l.getModulesList()) {
                        r.line(m.getPackage() + " " + m.getVersionName() + " [" + m.getState() + (m.getHasRootWorker() ? ", root worker" : "") + "]"
                                + (m.getProblem().isEmpty() ? "" : ": " + m.getProblem()));
                    }
                } catch (Exception e) {
                    r.kv("Error", err(e));
                }
            }

            for (Object[] log : LOGS) {
                String name = (String) log[0], file = (String) log[1];
                int max = (Integer) log[2];
                if (c == null) {
                    r.section("Log: " + file).line("(not available: the daemon is not reachable; `rhizome report` on a computer reads it over adb with root)");
                    continue;
                }
                try {
                    Daemon.LogTail t = Daemon.readLog(c, name, 4000);
                    r.log(file, t.text, max, t.totalBytes);
                } catch (Exception e) {
                    r.section("Log: " + file).line("(not available: " + err(e) + ")");
                }
            }
            r.log("manager logcat", ownLogcat(), 32 * 1024, -1);
        } finally {
            if (c != null) c.close();
        }
        return r.build();
    }

    /** This app's own recent logcat lines (an app may read its own log without READ_LOGS). */
    static String ownLogcat() {
        try {
            Process p = new ProcessBuilder("logcat", "-d", "-t", "300", "--pid=" + android.os.Process.myPid())
                    .redirectErrorStream(true).start();
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            try (InputStream in = p.getInputStream()) {
                byte[] buf = new byte[16 * 1024];
                int n;
                while ((n = in.read(buf)) > 0 && out.size() < 512 * 1024) out.write(buf, 0, n);
            }
            p.destroy();
            return out.toString(StandardCharsets.UTF_8.name());
        } catch (IOException e) {
            return "(logcat not available: " + e.getMessage() + ")";
        }
    }

    /** Writes the report to cache/share/ (older reports there are deleted first). */
    static File write(Context ctx, String text) throws IOException {
        File dir = ShareProvider.dir(ctx);
        File[] old = dir.listFiles((d, n) -> n.startsWith("rhizome-report-"));
        if (old != null) for (File f : old) f.delete();
        java.text.SimpleDateFormat fmt = new java.text.SimpleDateFormat("yyyyMMdd-HHmmss", java.util.Locale.ROOT);
        fmt.setTimeZone(java.util.TimeZone.getTimeZone("UTC"));
        File f = new File(dir, "rhizome-report-" + fmt.format(new java.util.Date()) + ".txt");
        try (OutputStream o = new FileOutputStream(f)) {
            o.write(text.getBytes(StandardCharsets.UTF_8));
        }
        return f;
    }

    /** Shows the report (so the user sees what is shared) with Share / Save / Close. */
    static void show(MainActivity a, File f, String text) {
        if (Ui.gone(a)) return;
        int max = 30_000;
        String preview = text.length() > max ? text.substring(0, max) + "\n… (" + (text.length() - max) + " more characters in the file)" : text;
        TextView t = Ui.mono(a, preview, 11);
        t.setTextIsSelectable(true);
        int p = Ui.dp(a, 16);
        t.setPadding(p, Ui.dp(a, 8), p, 0);
        ScrollView s = new ScrollView(a);
        s.addView(t);
        new AlertDialog.Builder(a)
                .setTitle(f.getName() + " (" + Ui.bytes(f.length()) + ")")
                .setView(s)
                .setPositiveButton("Share", (dlg, w) -> share(a, f))
                .setNeutralButton("Save…", (dlg, w) -> a.createDocument("text/plain", f.getName(), uri -> save(a, f, uri)))
                .setNegativeButton("Close", null)
                .show();
    }

    static void share(MainActivity a, File f) {
        Uri u = ShareProvider.uri(f);
        Intent i = new Intent(Intent.ACTION_SEND);
        i.setType("text/plain");
        i.putExtra(Intent.EXTRA_STREAM, u);
        i.putExtra(Intent.EXTRA_SUBJECT, "Rhizome bug report");
        i.putExtra(Intent.EXTRA_TEXT, "Rhizome bug report attached (" + f.getName() + "). "
                + "Please add what you did, what you expected and what happened: " + Setup.ISSUES);
        i.setClipData(ClipData.newRawUri(f.getName(), u));
        i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        try {
            a.startActivity(Intent.createChooser(i, "Share bug report"));
        } catch (ActivityNotFoundException e) {
            Ui.toast(a, "No app to share with; use Save");
        }
    }

    private static void save(MainActivity a, File f, Uri uri) {
        Setup.background(() -> {
            try (OutputStream o = a.getContentResolver().openOutputStream(uri, "wt")) {
                if (o == null) throw new IOException("cannot write the chosen file");
                o.write(java.nio.file.Files.readAllBytes(f.toPath()));
                Daemon.post(() -> Ui.toast(a, "Saved"));
            } catch (IOException | RuntimeException e) {
                Daemon.post(() -> Ui.info(a, "Could not save", String.valueOf(e.getMessage())));
            }
        });
    }
}
