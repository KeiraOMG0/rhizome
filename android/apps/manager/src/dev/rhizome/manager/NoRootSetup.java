package dev.rhizome.manager;

import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.net.LocalSocket;
import android.net.LocalSocketAddress;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;

import org.json.JSONObject;

import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

import dev.rhizome.client.DaemonClient;

/**
 * No-root setup (docs/NOROOT.md): Rhizome on a phone without root. A screen of its own, plus the
 * one hook the activity needs ({@link #install}).
 *
 * <ul>
 * <li>Root daemon reachable: nothing to do here.</li>
 * <li>The Shizuku app is running in adb mode (uid 2000): the manager starts the no-root daemon
 *     through Shizuku's {@code newProcess} ({@code --shell-mode --detach}) and talks to it through
 *     a {@code --relay} process per session ({@link #connector}). Apps may not connect to a
 *     shell-owned socket under the stock SELinux policy, which is why the relay exists.</li>
 * <li>No Shizuku: the manager cannot reach a no-root daemon at all; the screen shows the
 *     {@code rhizome noroot start} command for a computer.</li>
 * </ul>
 *
 * The daemon it starts is the manager APK's own native library ({@code librhizome_daemon.so},
 * installed by PackageManager, not writable by shell) with the helper classes from the APK
 * itself; when the build has none, the one {@code rhizome noroot start} pushed.
 *
 * Wiring (for MainActivity): call {@link #install} in onCreate, and show this screen when no
 * daemon answers and no root is present (e.g. from the module-missing screen).
 */
final class NoRootSetup extends MainActivity.Tab {
    static final String STATE_DIR = "/data/local/tmp/rhizome/state";
    static final String PUSHED_DAEMON = "/data/local/tmp/rhizome/bin/rhizome-daemon";
    static final String PUSHED_HELPER = "/data/local/tmp/rhizome/bin/helper.jar";
    static final String HOST_COMMAND = "rhizome noroot start";
    private static final String PREFS = "noroot", KEY_ENABLED = "enabled";
    private static final ExecutorService IO = Executors.newSingleThreadExecutor();

    private LinearLayout content;

    NoRootSetup(MainActivity a) {
        super(a);
    }

    // ---- the hook

    /**
     * Call once in MainActivity.onCreate: when the user turned no-root mode on (this screen),
     * every daemon session goes through Shizuku. Does nothing otherwise.
     */
    static void install(Context ctx) {
        DaemonClient.setConnector(enabled(ctx) ? connector(ctx.getApplicationContext()) : null);
    }

    static boolean enabled(Context ctx) {
        return ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getBoolean(KEY_ENABLED, false);
    }

    private static void setEnabled(Context ctx, boolean on) {
        SharedPreferences p = ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        p.edit().putBoolean(KEY_ENABLED, on).apply();
        install(ctx);
    }

    /** Whether the root daemon's socket accepts a connection (no handshake). Off the UI thread. */
    static boolean rootDaemonReachable() {
        LocalSocket s = new LocalSocket();
        try {
            s.connect(new LocalSocketAddress(DaemonClient.SOCKET, LocalSocketAddress.Namespace.FILESYSTEM));
            return true;
        } catch (IOException e) {
            return false;
        } finally {
            try {
                s.close();
            } catch (IOException ignored) {
            }
        }
    }

    static boolean shizukuInstalled(Context ctx) {
        try {
            ctx.getPackageManager().getPackageInfo(NoRootShizuku.SHIZUKU_PACKAGE, 0);
            return true;
        } catch (PackageManager.NameNotFoundException e) {
            return false;
        }
    }

    /** {daemon, helper}: the APK's own when it ships one, else what `rhizome noroot start` pushed. */
    static String[] daemonFiles(Context ctx) {
        File lib = new File(ctx.getApplicationInfo().nativeLibraryDir, "librhizome_daemon.so");
        if (lib.isFile()) return new String[]{lib.getPath(), ctx.getApplicationInfo().sourceDir};
        return new String[]{PUSHED_DAEMON, PUSHED_HELPER};
    }

    /** Sessions through a `--relay` process started by Shizuku (as shell). */
    static DaemonClient.Connector connector(Context ctx) {
        return timeoutMs -> {
            if (!NoRootShizuku.awaitBinder(3000)) throw new IOException("no-root mode: Shizuku is not running (start it in the Shizuku app)");
            String[] f = daemonFiles(ctx);
            NoRootShizuku.Proc p = NoRootShizuku.start(f[0], "--relay", "--state-dir", STATE_DIR);
            TimedInput in = new TimedInput(p.stdout, p::destroy, timeoutMs);
            return new DaemonClient.Transport() {
                @Override
                public InputStream input() {
                    return in;
                }

                @Override
                public OutputStream output() {
                    return p.stdin;
                }

                @Override
                public void setReadTimeout(int ms) {
                    in.timeoutMs = ms; // like SO_TIMEOUT on the socket: per read, 0 = none
                }

                @Override
                public void close() {
                    p.destroy();
                }
            };
        };
    }

    private static final java.util.concurrent.ScheduledExecutorService WATCHDOG = Executors.newSingleThreadScheduledExecutor(r -> {
        Thread t = new Thread(r, "rhizome-noroot-watchdog");
        t.setDaemon(true);
        return t;
    });

    /**
     * A read timeout for the relay's pipe, which has none of its own: a read that blocks longer
     * than {@code timeoutMs} ends the relay process, so the read fails with an IOException like
     * a socket read past SO_TIMEOUT. Without it a relay that never answers held a manager
     * thread forever (the short-call pool has three, so every screen then hung on "Loading").
     */
    static final class TimedInput extends java.io.FilterInputStream {
        volatile int timeoutMs;
        private final Runnable kill;
        private volatile boolean timedOut;

        TimedInput(InputStream in, Runnable kill, int timeoutMs) {
            super(in);
            this.kill = kill;
            this.timeoutMs = timeoutMs;
        }

        private java.util.concurrent.ScheduledFuture<?> arm() {
            int ms = timeoutMs;
            if (ms <= 0) return null;
            return WATCHDOG.schedule(() -> {
                timedOut = true;
                kill.run();
            }, ms, java.util.concurrent.TimeUnit.MILLISECONDS);
        }

        private IOException why(IOException e) {
            return timedOut ? new java.net.SocketTimeoutException("no answer from the no-root daemon through Shizuku in " + timeoutMs + " ms") : e;
        }

        @Override
        public int read() throws IOException {
            java.util.concurrent.ScheduledFuture<?> w = arm();
            try {
                int b = super.read();
                if (b < 0 && timedOut) throw why(new IOException("timed out"));
                return b;
            } catch (IOException e) {
                throw why(e);
            } finally {
                if (w != null) w.cancel(false);
            }
        }

        @Override
        public int read(byte[] b, int off, int len) throws IOException {
            java.util.concurrent.ScheduledFuture<?> w = arm();
            try {
                int n = super.read(b, off, len);
                if (n < 0 && timedOut) throw why(new IOException("timed out"));
                return n;
            } catch (IOException e) {
                throw why(e);
            } finally {
                if (w != null) w.cancel(false);
            }
        }
    }

    /** One control command (`--detach` start, `--noroot-status`, `--noroot-stop`): its JSON report. */
    static JSONObject control(Context ctx, String... args) throws Exception {
        String[] f = daemonFiles(ctx);
        String[] cmd = new String[args.length + 3];
        cmd[0] = f[0];
        System.arraycopy(args, 0, cmd, 1, args.length);
        cmd[args.length + 1] = "--state-dir";
        cmd[args.length + 2] = STATE_DIR;
        String out = NoRootShizuku.run(cmd);
        String[] lines = out.split("\n");
        for (int i = lines.length - 1; i >= 0; i--) {
            String l = lines[i].trim();
            if (l.startsWith("{")) return new JSONObject(l);
        }
        throw new IOException(out.trim().isEmpty() ? "no answer from " + f[0] : out.trim());
    }

    static JSONObject start(Context ctx) throws Exception {
        String[] f = daemonFiles(ctx);
        return control(ctx, "--shell-mode", "--detach", "--helper", f[1]);
    }

    // ---- the screen

    /** What the screen found (computed off the UI thread). */
    private static final class State {
        boolean root, shizuku, binder, permitted;
        int uid = -1;
        JSONObject status;
        String error;
    }

    @Override
    View build() {
        LinearLayout root = Ui.vertical(a);
        content = Ui.scrollPage(a, root);
        return root;
    }

    @Override
    void refresh() {
        view();
        Context ctx = a.getApplicationContext();
        IO.execute(() -> {
            State s = new State();
            s.root = rootDaemonReachable();
            s.shizuku = shizukuInstalled(ctx);
            s.binder = s.shizuku && NoRootShizuku.awaitBinder(1500);
            try {
                if (s.binder) {
                    s.uid = NoRootShizuku.serverUid();
                    s.permitted = NoRootShizuku.permitted();
                    if (s.permitted && s.uid != 0) s.status = control(ctx, "--noroot-status");
                }
            } catch (Exception e) {
                s.error = e.getMessage();
            }
            Daemon.post(() -> show(s));
        });
    }

    private void show(State s) {
        if (Ui.gone(a) || content == null) return;
        content.removeAllViews();
        content.addView(Ui.header(a, "Rhizome without root"));
        content.addView(Ui.muted(a, "Without root, Rhizome runs as shell (the adb user): device info, diagnostics, "
                + "processes, apps (list, install, uninstall), logs and performance work; root-only features show "
                + "\"needs root\". It stops when the phone restarts.", 14));
        LinearLayout c = Ui.card(a, "Status");
        content.addView(c);
        if (s.root) {
            c.addView(Ui.text(a, "The root daemon is running: no-root mode is not needed.", 15));
            if (enabled(a)) addButton(c, "Turn no-root mode off", () -> {
                setEnabled(a, false);
                refresh();
            });
            return;
        }
        if (!s.shizuku) {
            c.addView(Ui.text(a, "Shizuku is not installed. Without it, the manager cannot reach Rhizome on a phone "
                    + "without root. From a computer with adb, run:", 15));
            hostCommand(c);
            c.addView(Ui.muted(a, "Or install the Shizuku app, start it (wireless debugging or adb), and come back here.", 14));
            addButton(c, "Check again", this::refresh);
            return;
        }
        if (!s.binder) {
            c.addView(Ui.text(a, "Shizuku is installed but not running. Start it in the Shizuku app, then check again.", 15));
            addButton(c, "Check again", this::refresh);
            hostCommand(c);
            return;
        }
        if (s.uid == 0) {
            c.addView(Ui.text(a, "Shizuku runs with root here. With root, install the Rhizome module instead "
                    + "(no-root mode runs only as shell).", 15));
            return;
        }
        if (!s.permitted) {
            c.addView(Ui.text(a, "Allow Rhizome in Shizuku so it can start the no-root daemon as shell.", 15));
            addButton(c, "Allow in Shizuku", () -> work(NoRootShizuku::requestPermission, ok -> {
                if (!ok) shizukuDenied();
                refresh();
            }));
            return;
        }
        if (s.error != null) c.addView(Ui.colored(a, s.error, 14, Ui.RED));
        boolean running = s.status != null && s.status.optBoolean("running");
        JSONObject run = s.status == null ? null : s.status.optJSONObject("run");
        Ui.row(c, "Daemon", running ? "running" : "not running");
        if (run != null && running) {
            Ui.row(c, "pid", String.valueOf(run.optLong("pid")));
            Ui.row(c, "Version", run.optString("version"));
        } else if (s.status != null && !s.status.optString("detail").isEmpty()) {
            Ui.row(c, "Detail", s.status.optString("detail"));
        }
        Ui.row(c, "Manager uses it", enabled(a) ? "yes" : "no");
        if (!running) {
            addButton(c, "Start", () -> work(() -> start(a.getApplicationContext()), r -> {
                if (r.optBoolean("running")) setEnabled(a, true);
                else Ui.info(a, "Could not start", r.optString("detail"));
                refresh();
            }));
        } else {
            if (!enabled(a)) addButton(c, "Use it in the manager", () -> {
                setEnabled(a, true);
                refresh();
            });
            addButton(c, "Stop", () -> Ui.confirm(a, "Stop the no-root daemon?", "Rhizome stops until you start it again.", "Stop", false,
                    () -> work(() -> control(a.getApplicationContext(), "--noroot-stop"), r -> refresh())));
        }
        if (enabled(a)) addButton(c, "Turn no-root mode off", () -> {
            setEnabled(a, false);
            refresh();
        });
    }

    private void hostCommand(LinearLayout c) {
        c.addView(Ui.mono(a, HOST_COMMAND, 15));
        addButton(c, "Copy command", () -> Ui.copy(a, HOST_COMMAND));
    }

    private void addButton(LinearLayout parent, String label, Runnable r) {
        Button b = Ui.button(a, label);
        b.setOnClickListener(v -> r.run());
        parent.addView(b, Ui.wrap());
    }

    interface Work<T> {
        T run() throws Exception;
    }

    interface Then<T> {
        void ok(T result);
    }

    /**
     * Shizuku said no (or nobody answered within a minute). Shizuku 13.6 asks again on the next
     * tap; if a Shizuku version or a "deny forever" choice stops it from asking, the way back is the
     * Shizuku app's list of authorized apps.
     */
    private void shizukuDenied() {
        android.content.Intent open = a.getPackageManager().getLaunchIntentForPackage(NoRootShizuku.SHIZUKU_PACKAGE);
        android.app.AlertDialog.Builder b = new android.app.AlertDialog.Builder(a)
                .setTitle("Shizuku did not allow Rhizome")
                .setMessage("No-root mode needs Rhizome to be allowed in Shizuku. Tap “Allow in Shizuku” "
                        + "to be asked again. If Shizuku does not ask, open the Shizuku app, go to its list of "
                        + "authorized apps and switch Rhizome on, then come back here.")
                .setPositiveButton("OK", null);
        if (open != null) b.setNeutralButton("Open Shizuku", (x, w) -> {
            try {
                a.startActivity(open);
            } catch (android.content.ActivityNotFoundException e) {
                Ui.toast(a, "Cannot open the Shizuku app");
            }
        });
        b.show();
    }

    private <T> void work(Work<T> w, Then<T> then) {
        IO.execute(() -> {
            try {
                T r = w.run();
                Daemon.post(() -> {
                    if (!Ui.gone(a)) then.ok(r);
                });
            } catch (Exception e) {
                Daemon.post(() -> Ui.error(a, "No-root mode", e));
            }
        });
    }
}
