package dev.rhizome.manager;

import android.content.Intent;
import android.net.Uri;
import android.os.SystemClock;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Spinner;
import android.widget.TextView;

import java.io.OutputStream;
import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Date;
import java.util.List;
import java.util.Locale;

import dev.rhizome.manager.support.Requests;
import dev.rhizome.proto.Protocol.CpuCore;
import dev.rhizome.proto.Protocol.CpuInfo;
import dev.rhizome.proto.Protocol.DiskRate;
import dev.rhizome.proto.Protocol.GpuInfo;
import dev.rhizome.proto.Protocol.MemoryInfo;
import dev.rhizome.proto.Protocol.NetRate;
import dev.rhizome.proto.Protocol.PerfSnapshot;
import dev.rhizome.proto.Protocol.PowerInfo;
import dev.rhizome.proto.Protocol.ProcessCpu;
import dev.rhizome.proto.Protocol.ThermalZone;

/**
 * Like {@code rhizome perf watch} and {@code rhizome perf trace}: a live full view from the
 * perf.stream download (one delimited PerfSnapshot per interval; the stream runs only while
 * this screen is shown, and closing the connection stops it), and Perfetto recording
 * (perf.trace: preset or a custom TraceConfig text file (--config), duration, buffer size
 * (--buffer-mb), progress, saved through ACTION_CREATE_DOCUMENT, then opened at ui.perfetto.dev).
 */
final class PerfTab extends MainActivity.Tab {
    private static final int[] INTERVALS = {1000, 2000, 5000};
    private static final String[] PRESETS = {"default", "cpu", "memory", "power"};
    private static final int[] DURATIONS = {5, 10, 30, 60, 120};
    private static final int TOP = 10;

    private int interval = 1;
    private int preset = 0;
    private int duration = 1;
    private int buffer = 0;
    /** A custom Perfetto TraceConfig (text format) picked by the user, or null for the preset. */
    private String config;
    private String configName = "";
    private TextView configInfo;
    private Daemon.Job stream;
    private LinearLayout body;
    private TextView status;
    private Button toggle;
    private boolean paused;

    PerfTab(MainActivity a) {
        super(a);
    }

    @Override
    View build() {
        LinearLayout root = Ui.vertical(a);
        LinearLayout controls = Ui.horizontal(a);
        controls.setPadding(dp(16), 0, dp(16), 0);
        String[] iv = new String[INTERVALS.length];
        for (int i = 0; i < iv.length; i++) iv[i] = "every " + INTERVALS[i] / 1000 + " s";
        Spinner sp = Ui.spinner(a, iv, interval, i -> {
            interval = i;
            restart();
        });
        controls.addView(sp, Ui.weight(1f));
        toggle = Ui.flat(a, "Pause");
        toggle.setOnClickListener(v -> {
            paused = !paused;
            toggle.setText(paused ? "Resume" : "Pause");
            if (paused) stop();
            else restart();
        });
        controls.addView(toggle, Ui.wrap());
        root.addView(controls, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        status = Ui.muted(a, "", 12);
        status.setPadding(dp(16), 0, dp(16), 0);
        root.addView(status);

        ScrollView s = new ScrollView(a);
        LinearLayout page = Ui.page(a);
        page.addView(traceCard());
        body = Ui.vertical(a);
        body.addView(Ui.muted(a, "Starting the live stream…", 14));
        page.addView(body);
        s.addView(page);
        root.addView(s, new LinearLayout.LayoutParams(Ui.MATCH, 0, 1f));
        return root;
    }

    @Override
    void refresh() {
        view();
        if (!paused && stream == null) start();
    }

    private void restart() {
        stop();
        if (!paused) start();
    }

    private void stop() {
        if (stream != null) stream.cancel();
        stream = null;
        status.setText(paused ? "paused" : "");
    }

    private void start() {
        int ms = INTERVALS[interval];
        status.setText("connecting…");
        Daemon.Job[] self = new Daemon.Job[1];
        self[0] = a.job(Daemon.CAPS, Daemon.TIMEOUT_MS, c -> Daemon.perfStream(c, ms, 3600, TOP, s -> {
            if (stream != self[0]) return;
            if (!a.showing(this)) { // left the screen: stop the stream
                self[0].cancel();
                stream = null;
                return;
            }
            render(s);
            status.setText("live · every " + ms / 1000 + " s · " + Ui.time(s.getTimestampMs()));
        }), (h, v) -> {
            // 3600 samples done: continue while shown (the CLI chains streams the same way)
            if (stream == self[0]) {
                stream = null;
                if (a.showing(this) && !paused) start();
            }
        }, e -> {
            if (stream != self[0]) return;
            stream = null;
            if (e instanceof Daemon.Cancelled) return;
            body.removeAllViews();
            body.addView(Ui.colored(a, Daemon.unsupported(e)
                    ? "The installed Rhizome module does not provide live performance data yet. Update the module."
                    : Daemon.explain(e), 13, Ui.AMBER));
            status.setText("stopped");
        });
        stream = self[0];
    }

    // ---- live view (the same sections as `rhizome perf`)

    private void render(PerfSnapshot s) {
        body.removeAllViews();
        CpuInfo cpu = s.getCpu();
        LinearLayout c = card("CPU");
        Ui.row(c, "Usage", String.format(Locale.US, "%.1f %%  (user %.1f · system %.1f · iowait %.1f · irq %.1f)",
                cpu.getUsagePercent(), cpu.getUserPercent(), cpu.getSystemPercent(), cpu.getIowaitPercent(), cpu.getIrqPercent()));
        Ui.row(c, "Load", String.format(Locale.US, "%.2f  %.2f  %.2f  ·  %d running / %d tasks",
                cpu.getLoad1(), cpu.getLoad5(), cpu.getLoad15(), cpu.getRunning(), cpu.getTotalTasks()));
        for (CpuCore k : cpu.getCoresList()) {
            String v = !k.getOnline() ? "offline" : String.format(Locale.US, "%5.1f %%  %s  (%s–%s)  %s",
                    k.getUsagePercent(), mhz(k.getFreqKhz()), mhz(k.getMinKhz()), mhz(k.getMaxKhz()), k.getGovernor());
            Ui.row(c, "cpu" + k.getId() + " · c" + k.getCluster(), v);
        }

        MemoryInfo m = s.getMemory();
        if (m.getTotalKb() > 0) {
            LinearLayout mc = card("Memory");
            long used = m.getTotalKb() - m.getAvailableKb();
            Ui.row(mc, "Used", String.format(Locale.US, "%s of %s (%.0f %%)", Ui.kb(used), Ui.kb(m.getTotalKb()), used * 100.0 / m.getTotalKb()));
            Ui.row(mc, "Available", Ui.kb(m.getAvailableKb()) + " · free " + Ui.kb(m.getFreeKb()));
            Ui.row(mc, "Cached", Ui.kb(m.getCachedKb()) + " · buffers " + Ui.kb(m.getBuffersKb()));
            Ui.row(mc, "Shmem / slab", Ui.kb(m.getShmemKb()) + " / " + Ui.kb(m.getSlabKb()));
            if (m.getSwapTotalKb() > 0) Ui.row(mc, "Swap", Ui.kb(m.getSwapTotalKb() - m.getSwapFreeKb()) + " of " + Ui.kb(m.getSwapTotalKb()));
            if (m.getZramUsedKb() > 0) Ui.row(mc, "zram", Ui.kb(m.getZramUsedKb()) + " compressed");
            if (m.getPsiSomeAvg10() >= 0) Ui.row(mc, "Pressure", String.format(Locale.US, "some %.2f · full %.2f (avg10)", m.getPsiSomeAvg10(), m.getPsiFullAvg10()));
        }

        GpuInfo g = s.getGpu();
        LinearLayout gc = card("GPU");
        if (!g.getSource().isEmpty()) {
            Ui.row(gc, "Busy", String.format(Locale.US, "%.0f %%", g.getBusyPercent()));
            Ui.row(gc, "Frequency", g.getFreqMhz() + (g.getMaxFreqMhz() > 0 ? " / " + g.getMaxFreqMhz() : "") + " MHz");
            Ui.row(gc, "Name", g.getName() + " (" + g.getSource() + ")");
        } else {
            gc.addView(Ui.muted(a, "Not reported by this kernel.", 13));
        }

        if (s.hasPower()) {
            PowerInfo p = s.getPower();
            LinearLayout pc = card("Power");
            String dir = p.getCurrentUa() > 0 ? "charging" : p.getCurrentUa() < 0 ? "discharging" : "idle";
            Ui.row(pc, "Power", String.format(Locale.US, "%+.2f W (%s)", p.getPowerMw() / 1000.0, dir));
            Ui.row(pc, "Current", String.format(Locale.US, "%+.0f mA · %.3f V", p.getCurrentUa() / 1000.0, p.getVoltageMv() / 1000.0));
            Ui.row(pc, "Battery", String.format(Locale.US, "%d %% · %.1f °C", p.getLevelPercent(), p.getTemperatureDecicelsius() / 10.0));
        }

        if (s.getDisksCount() > 0) {
            LinearLayout dc = card("Disks");
            for (DiskRate d : s.getDisksList()) {
                Ui.row(dc, d.getDevice(), "read " + Ui.bytes(d.getReadBytesPerS()) + "/s · write " + Ui.bytes(d.getWriteBytesPerS())
                        + "/s · " + String.format(Locale.US, "%.0f %% busy", d.getBusyPercent()));
            }
        }
        if (s.getNetworkCount() > 0) {
            LinearLayout nc = card("Network");
            for (NetRate n : s.getNetworkList()) {
                Ui.row(nc, n.getInterface(), "↓ " + Ui.bytes(n.getRxBytesPerS()) + "/s · ↑ " + Ui.bytes(n.getTxBytesPerS()) + "/s");
            }
        }
        if (s.getThermalCount() > 0) {
            LinearLayout tc = card("Thermal");
            List<ThermalZone> zones = new ArrayList<>(s.getThermalList());
            zones.sort((x, y) -> Integer.compare(y.getTemperatureMillicelsius(), x.getTemperatureMillicelsius()));
            for (int i = 0; i < zones.size() && i < 12; i++) {
                ThermalZone z = zones.get(i);
                Ui.row(tc, z.getName(), String.format(Locale.US, "%.1f °C", z.getTemperatureMillicelsius() / 1000.0));
            }
        }
        if (s.getTopCount() > 0) {
            LinearLayout pc = card("Busiest processes (% of one core)");
            for (ProcessCpu p : s.getTopList()) {
                String name = p.getPackage().isEmpty() ? p.getName() : Daemon.label(a, p.getPackage()) + " (" + p.getPackage() + ")";
                Ui.row(pc, String.format(Locale.US, "%.1f %%", p.getCpuPercent()), name + " · pid " + p.getPid() + " · " + Ui.kb(p.getRssKb()));
            }
        }
    }

    private LinearLayout card(String title) {
        LinearLayout c = Ui.card(a, title);
        body.addView(c);
        return c;
    }

    private static String mhz(int khz) {
        if (khz <= 0) return "?";
        return khz >= 1_000_000 ? String.format(Locale.US, "%.2f GHz", khz / 1e6) : (khz / 1000) + " MHz";
    }

    // ---- Perfetto

    private View traceCard() {
        LinearLayout c = Ui.card(a, "Record a Perfetto trace");
        c.addView(Ui.muted(a, "Recorded by the platform's own perfetto on the device, then saved where you choose. "
                + "Open the file at ui.perfetto.dev.", 12));
        LinearLayout r = Ui.horizontal(a);
        String[] d = new String[DURATIONS.length];
        for (int i = 0; i < d.length; i++) d[i] = DURATIONS[i] + " s";
        r.addView(Ui.spinner(a, PRESETS, preset, i -> preset = i), Ui.weight(1f));
        r.addView(Ui.spinner(a, d, duration, i -> duration = i), Ui.weight(1f));
        Button rec = Ui.button(a, "Record");
        rec.setOnClickListener(v -> record());
        r.addView(rec, Ui.wrap());
        c.addView(r, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        c.addView(Ui.muted(a, "default = scheduling, frequencies, memory counters · cpu · memory · power", 11));
        LinearLayout r2 = Ui.horizontal(a);
        String[] b = new String[Requests.BUFFER_MB.length];
        for (int i = 0; i < b.length; i++) b[i] = Requests.BUFFER_MB[i] == 0 ? "buffer 32 MiB (default)" : "buffer " + Requests.BUFFER_MB[i] + " MiB";
        r2.addView(Ui.spinner(a, b, buffer, i -> buffer = i), Ui.weight(1f));
        Button cfg = Ui.flat(a, "Config file…");
        cfg.setOnClickListener(v -> pickConfig());
        r2.addView(cfg, Ui.wrap());
        c.addView(r2, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        configInfo = Ui.muted(a, "", 11);
        configInfo.setVisibility(View.GONE);
        Ui.tappable(configInfo);
        configInfo.setOnClickListener(v -> {
            config = null;
            configName = "";
            configInfo.setVisibility(View.GONE);
        });
        c.addView(configInfo);
        return c;
    }

    /** A Perfetto TraceConfig in text format (.pbtxt, at most 64 KiB) instead of the preset, like --config. */
    private void pickConfig() {
        a.openDocument(new String[]{"text/plain", "application/octet-stream"}, uri -> Setup.background(() -> {
            String name = Files.displayName(a, uri, "config.pbtxt");
            try (java.io.InputStream in = a.getContentResolver().openInputStream(uri)) {
                if (in == null) throw new java.io.IOException("cannot open the document");
                java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
                byte[] buf = new byte[8192];
                int n;
                while ((n = in.read(buf)) > 0) {
                    out.write(buf, 0, n);
                    if (out.size() > 64 * 1024) throw new java.io.IOException("larger than 64 KiB (the daemon's limit)");
                }
                String text = Daemon.utf8(out.toByteArray());
                if (text == null) throw new java.io.IOException("not UTF-8 text (a TraceConfig in text format, .pbtxt)");
                Daemon.post(() -> {
                    config = text;
                    configName = name;
                    configInfo.setText("Custom config: " + name + " (" + Ui.bytes(text.length()) + "; replaces the preset; the duration still caps it). Tap to remove.");
                    configInfo.setVisibility(View.VISIBLE);
                });
            } catch (Exception e) {
                Daemon.post(() -> Ui.info(a, "Cannot use " + name, String.valueOf(e.getMessage())));
            }
        }));
    }

    private void record() {
        String p = PRESETS[preset];
        int secs = DURATIONS[duration];
        String cfg = config;
        int bufKb = Requests.bufferKb(Requests.BUFFER_MB[buffer]);
        String name = "rhizome-" + new SimpleDateFormat("yyyyMMdd-HHmmss", Locale.US).format(new Date()) + "-" + (cfg != null ? "custom" : p) + ".perfetto-trace";
        a.createDocument("application/octet-stream", name, uri -> trace(uri, p, secs, cfg, bufKb));
    }

    private void trace(Uri uri, String p, int secs, String cfg, int bufKb) {
        Daemon.Job[] job = new Daemon.Job[1];
        Ui.Progress prog = new Ui.Progress(a, "Perfetto trace", () -> job[0].cancel());
        long t0 = SystemClock.elapsedRealtime();
        long[] got = {0};
        Runnable[] tick = new Runnable[1];
        tick[0] = () -> {
            if (job[0] == null || got[0] < 0) return;
            if (got[0] == 0) {
                long t = (SystemClock.elapsedRealtime() - t0) / 1000;
                prog.update(t <= secs ? "Recording on the device… " + t + " / " + secs + " s" : "Stopping perfetto… " + t + " s", Math.min(t, secs), secs);
                body.postDelayed(tick[0], 250);
            }
        };
        job[0] = a.job(Daemon.CAPS, Daemon.TIMEOUT_MS, c -> {
            try (OutputStream out = a.getContentResolver().openOutputStream(uri, "wt")) {
                if (out == null) throw new java.io.IOException("cannot open the document");
                return Daemon.perfTrace(c, secs * 1000, p, cfg, bufKb, out, n -> Daemon.post(() -> {
                    got[0] = n;
                    prog.update("Downloading… " + Ui.bytes(n), 0, 0);
                }));
            }
        }, (h, info) -> {
            got[0] = -1;
            prog.dismiss();
            String v = info.getPerfettoVersion().isEmpty() ? "" : "\n" + info.getPerfettoVersion();
            String msg = "Saved " + Ui.bytes(info.getSize()) + " (" + info.getDurationMs() / 1000 + " s, preset " + info.getPreset() + ")" + v
                    + "\n\nOpen it at https://ui.perfetto.dev (Open trace file)."
                    + (info.getNote().isEmpty() ? "" : "\n" + info.getNote());
            if (Ui.gone(a)) return;
            new android.app.AlertDialog.Builder(a)
                    .setTitle("Trace saved")
                    .setMessage(msg)
                    .setPositiveButton("OK", null)
                    .setNeutralButton("Open ui.perfetto.dev", (d, w) -> {
                        try {
                            a.startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse("https://ui.perfetto.dev")));
                        } catch (RuntimeException e) {
                            Ui.toast(a, "No browser");
                        }
                    })
                    .show();
        }, e -> {
            got[0] = -1;
            prog.dismiss();
            Files.deleteQuietly(a, uri);
            Ui.error(a, Daemon.unsupported(e) ? "Update the module" : "Trace failed", e);
        });
        body.post(tick[0]);
    }
}
