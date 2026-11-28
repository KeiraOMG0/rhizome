package dev.rhizome.manager;

import android.graphics.drawable.GradientDrawable;
import android.os.Handler;
import android.os.Looper;
import android.view.Gravity;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

import java.util.Locale;

import dev.rhizome.proto.Protocol.CpuCore;
import dev.rhizome.proto.Protocol.CpuInfo;
import dev.rhizome.proto.Protocol.GpuInfo;
import dev.rhizome.proto.Protocol.MemoryInfo;
import dev.rhizome.proto.Protocol.PerfSnapshot;
import dev.rhizome.proto.Protocol.PowerInfo;
import dev.rhizome.proto.Protocol.ProcessCpu;

/**
 * Live performance summary (M6) at the top of the Device tab: CPU with per-core mini bars,
 * memory, power, GPU and the five busiest processes, from {@code perf.snapshot} about every
 * 2 s. Polls only while the Device tab is on screen and the activity is resumed; stops for
 * good when the daemon is too old (UNSUPPORTED_OPERATION) or refuses the capability.
 */
final class PerfCard {
    private static final int WINDOW_MS = 500;
    private static final int TOP = 5;
    private static final long PERIOD_MS = 2000;
    private static final long RETRY_MS = 5000;

    private final MainActivity a;
    private final MainActivity.Tab tab;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final LinearLayout card;
    private final LinearLayout body;
    private final TextView status;
    private boolean polling;
    private boolean stopped;

    PerfCard(MainActivity a, MainActivity.Tab tab) {
        this.a = a;
        this.tab = tab;
        card = Ui.vertical(a);
        int p = Ui.dp(a, 12);
        card.setPadding(p, p, p, p);
        GradientDrawable bg = new GradientDrawable();
        bg.setCornerRadius(Ui.dp(a, 10));
        bg.setStroke(Math.max(1, Ui.dp(a, 1)), 0x44888888);
        card.setBackground(bg);
        LinearLayout head = new LinearLayout(a);
        head.addView(Ui.bold(a, "Performance", 17), Ui.weight(1f));
        status = Ui.muted(a, "", 12);
        head.addView(status, Ui.wrap());
        card.addView(head);
        body = Ui.vertical(a);
        body.addView(Ui.muted(a, "Measuring…", 14));
        card.addView(body);
    }

    View view() {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP);
        lp.bottomMargin = Ui.dp(a, 12);
        card.setLayoutParams(lp);
        return card;
    }

    /** Starts polling if it is not running (called whenever the tab is shown or refreshed). */
    void start() {
        if (stopped || polling) return;
        polling = true;
        tick();
    }

    private void tick() {
        if (!a.showing(tab)) {
            polling = false; // resumes on the next refresh
            return;
        }
        status.setText("updating…");
        Daemon.run(c -> Daemon.perfSnapshot(c, WINDOW_MS, TOP), Daemon.done((h, s) -> {
            if (!a.showing(tab)) {
                polling = false;
                return;
            }
            render(s);
            status.setText("live · every 2 s");
            main.postDelayed(this::tick, PERIOD_MS - WINDOW_MS);
        }, e -> {
            if (!a.showing(tab)) {
                polling = false;
                return;
            }
            body.removeAllViews();
            String code = e instanceof dev.rhizome.client.DaemonClient.DaemonException ? ((dev.rhizome.client.DaemonClient.DaemonException) e).code : "";
            if (Daemon.unsupported(e)) {
                body.addView(Ui.colored(a, "The installed Rhizome module does not provide performance data yet. Update the module.", 13, Ui.AMBER));
                stop();
            } else if ("PERMISSION_DENIED".equals(code) || "CAPABILITY_UNAVAILABLE".equals(code)) {
                body.addView(Ui.colored(a, Daemon.explain(e), 13, Ui.AMBER));
                stop();
            } else {
                body.addView(Ui.colored(a, Daemon.explain(e), 13, Ui.AMBER));
                status.setText("retrying…");
                main.postDelayed(this::tick, RETRY_MS);
            }
        }));
    }

    private void stop() {
        stopped = true;
        polling = false;
        status.setText("");
    }

    private void render(PerfSnapshot s) {
        body.removeAllViews();
        CpuInfo cpu = s.getCpu();
        row("CPU", String.format(Locale.US, "%.0f %%  ·  load %.2f  ·  %d tasks", cpu.getUsagePercent(), cpu.getLoad1(), cpu.getTotalTasks()));
        if (cpu.getCoresCount() > 0) body.addView(coreBars(cpu));
        MemoryInfo m = s.getMemory();
        if (m.getTotalKb() > 0) {
            long used = m.getTotalKb() - m.getAvailableKb();
            String v = String.format(Locale.US, "%s of %s (%.0f %%)", kb(used), kb(m.getTotalKb()), used * 100.0 / m.getTotalKb());
            if (m.getZramUsedKb() > 0) v += "  ·  zram " + kb(m.getZramUsedKb());
            row("Memory", v);
        }
        if (s.hasPower()) {
            PowerInfo p = s.getPower();
            String dir = p.getCurrentUa() > 0 ? "charging" : p.getCurrentUa() < 0 ? "discharging" : "idle";
            row("Power", String.format(Locale.US, "%+.2f W %s  ·  %d %%  ·  %.1f °C", p.getPowerMw() / 1000.0, dir, p.getLevelPercent(), p.getTemperatureDecicelsius() / 10.0));
        }
        GpuInfo g = s.getGpu();
        if (!g.getSource().isEmpty()) {
            String f = g.getMaxFreqMhz() > 0 ? g.getFreqMhz() + " / " + g.getMaxFreqMhz() + " MHz" : g.getFreqMhz() + " MHz";
            row("GPU", String.format(Locale.US, "%.0f %%  ·  %s  ·  %s", g.getBusyPercent(), f, g.getName()));
        } else {
            row("GPU", "not reported by this kernel");
        }
        if (s.getTopCount() > 0) {
            TextView h = Ui.muted(a, "Busiest processes (% of one core)", 12);
            h.setPadding(0, Ui.dp(a, 8), 0, 0);
            body.addView(h);
            for (ProcessCpu p : s.getTopList()) {
                String name = p.getPackage().isEmpty() ? p.getName() : String.valueOf(Daemon.label(a, p.getPackage()));
                row(String.format(Locale.US, "%.0f %%", p.getCpuPercent()), name + "  ·  " + kb(p.getRssKb()));
            }
        }
    }

    /** One mini bar per core (height = usage; grey stub = offline). */
    private View coreBars(CpuInfo cpu) {
        LinearLayout bars = new LinearLayout(a);
        bars.setOrientation(LinearLayout.HORIZONTAL);
        int h = Ui.dp(a, 36);
        for (CpuCore c : cpu.getCoresList()) {
            FrameLayout slot = new FrameLayout(a);
            GradientDrawable track = new GradientDrawable();
            track.setColor(0x22888888);
            track.setCornerRadius(Ui.dp(a, 3));
            slot.setBackground(track);
            View fill = new View(a);
            float pct = c.getOnline() ? Math.max(0f, Math.min(100f, c.getUsagePercent())) : 0f;
            int fh = c.getOnline() ? Math.max(Ui.dp(a, 2), Math.round(h * pct / 100f)) : Ui.dp(a, 2);
            GradientDrawable fg = new GradientDrawable();
            fg.setCornerRadius(Ui.dp(a, 3));
            fg.setColor(!c.getOnline() ? 0x66888888 : pct >= 85 ? Ui.RED : pct >= 50 ? Ui.AMBER : Ui.GREEN);
            fill.setBackground(fg);
            slot.addView(fill, new FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, fh, Gravity.BOTTOM));
            slot.setContentDescription(String.format(Locale.US, "cpu%d %s", c.getId(), c.getOnline() ? Math.round(pct) + " %" : "offline"));
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0, h, 1f);
            lp.setMargins(Ui.dp(a, 2), Ui.dp(a, 4), Ui.dp(a, 2), Ui.dp(a, 4));
            bars.addView(slot, lp);
        }
        return bars;
    }

    private void row(String key, String value) {
        LinearLayout r = new LinearLayout(a);
        r.setPadding(0, Ui.dp(a, 3), 0, 0);
        r.addView(Ui.muted(a, key, 14), new LinearLayout.LayoutParams(Ui.dp(a, 72), Ui.WRAP));
        r.addView(Ui.text(a, value, 14), Ui.weight(1f));
        body.addView(r);
    }

    private static String kb(long k) {
        if (k >= 1024L * 1024) return String.format(Locale.US, "%.1f GB", k / (1024.0 * 1024.0));
        if (k >= 1024) return String.format(Locale.US, "%.0f MB", k / 1024.0);
        return k + " KB";
    }
}
