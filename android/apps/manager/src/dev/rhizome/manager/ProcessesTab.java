package dev.rhizome.manager;

import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.View;
import android.view.ViewGroup;
import android.widget.BaseAdapter;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.ScrollView;
import android.widget.Spinner;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.Comparator;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;

import dev.rhizome.proto.Protocol.Process;
import dev.rhizome.proto.Protocol.ProcessDetail;

/**
 * Like {@code rhizome process list / tree / monitor / info / signal}: the process list
 * (process.list) with search, sort by CPU / memory / name / pid, kernel threads on or off, a
 * tree view, a live monitor (a new list every 2 s while the screen is shown; CPU % is computed
 * from the CPU time between two samples, like the CLI's monitor), and a detail view
 * (process.info) with signals (process.signal) and Force stop for app processes (apps.stop).
 */
final class ProcessesTab extends MainActivity.Tab {
    private static final int SORT_CPU = 0, SORT_MEM = 1, SORT_NAME = 2, SORT_PID = 3;
    private static final String[] SIGNALS = {"TERM", "KILL", "INT", "HUP", "STOP", "CONT"};
    private static final long LIVE_MS = 2000;

    private final List<Process> all = new ArrayList<>();
    /** Rows shown: process + tree depth. */
    private final List<Process> shown = new ArrayList<>();
    private final List<Integer> depth = new ArrayList<>();
    /** CPU % per pid between the last two samples (live mode). */
    private final Map<Integer, Double> cpuRate = new HashMap<>();
    private Map<String, Long> lastCpu = new HashMap<>();
    private long lastSampleAt;

    private int sort = SORT_MEM;
    private boolean tree, live, kernel, loading;
    private String filter = "";
    private final Handler main = new Handler(Looper.getMainLooper());

    private FrameLayout frame;
    private View listView;
    private TextView info;
    private Adapter adapter;
    private Integer detailPid;

    ProcessesTab(MainActivity a) {
        super(a);
    }

    @Override
    View build() {
        frame = new FrameLayout(a);
        LinearLayout v = Ui.vertical(a);
        v.setPadding(dp(16), 0, dp(16), 0);
        EditText search = Ui.input(a, "Search name, command, package or pid");
        Ui.onText(search, s -> {
            filter = s.trim().toLowerCase(Locale.ROOT);
            apply();
        });
        v.addView(search, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));

        LinearLayout r1 = Ui.horizontal(a);
        r1.addView(Ui.muted(a, "Sort", 14), Ui.wrap());
        Spinner sp = Ui.spinner(a, new String[]{"CPU", "Memory", "Name", "PID"}, sort, i -> {
            sort = i;
            apply();
        });
        r1.addView(sp, Ui.weight(1f));
        CheckBox treeBox = Ui.check(a, "Tree", false);
        treeBox.setOnCheckedChangeListener((x, on) -> {
            tree = on;
            apply();
        });
        r1.addView(treeBox, Ui.wrap());
        v.addView(r1, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));

        LinearLayout r2 = Ui.horizontal(a);
        CheckBox k = Ui.check(a, "Kernel threads", false);
        k.setOnCheckedChangeListener((x, on) -> {
            kernel = on;
            apply();
        });
        r2.addView(k, Ui.weight(1f));
        CheckBox liveBox = Ui.check(a, "Live", false);
        liveBox.setOnCheckedChangeListener((x, on) -> {
            live = on;
            if (on) {
                load();
            } else { // back to total CPU time (a % needs two samples close together)
                cpuRate.clear();
                apply();
            }
        });
        r2.addView(liveBox, Ui.wrap());
        Button refresh = Ui.flat(a, "Refresh");
        refresh.setOnClickListener(x -> load());
        r2.addView(refresh, Ui.wrap());
        v.addView(r2, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));

        info = Ui.muted(a, "", 12);
        v.addView(info);
        ListView list = new ListView(a);
        adapter = new Adapter();
        list.setAdapter(adapter);
        list.setOnItemClickListener((p, view, pos, id) -> openDetail(shown.get(pos).getPid()));
        v.addView(list, new LinearLayout.LayoutParams(Ui.MATCH, 0, 1f));
        listView = v;
        frame.addView(listView);
        return frame;
    }

    @Override
    void refresh() {
        view();
        if (detailPid != null) openDetail(detailPid);
        else load();
    }

    @Override
    boolean back() {
        if (detailPid == null) return false;
        detailPid = null;
        frame.removeAllViews();
        frame.addView(listView);
        load();
        return true;
    }

    private void load() {
        if (loading) return;
        loading = true;
        if (all.isEmpty()) info.setText("Loading processes…");
        call(Daemon::processes, (h, l) -> {
            loading = false;
            sample(l.getProcessesList());
            all.clear();
            all.addAll(l.getProcessesList());
            apply();
            scheduleLive();
        }, e -> {
            loading = false;
            all.clear();
            apply();
            info.setText(Daemon.explain(e));
        });
    }

    /** Live monitor: next sample in 2 s while this screen (list view) is on screen. */
    private void scheduleLive() {
        if (!live) return;
        main.postDelayed(() -> {
            if (live && detailPid == null && a.showing(this)) load();
        }, LIVE_MS);
    }

    private static String key(Process p) {
        return p.getPid() + "@" + p.getStartMs();
    }

    private void sample(List<Process> now) {
        long t = SystemClock.elapsedRealtime();
        Map<String, Long> cpu = new HashMap<>();
        cpuRate.clear();
        long dt = t - lastSampleAt;
        for (Process p : now) {
            cpu.put(key(p), p.getCpuMs());
            Long before = lastCpu.get(key(p));
            if (live && before != null && dt > 0 && lastSampleAt > 0) cpuRate.put(p.getPid(), (p.getCpuMs() - before) * 100.0 / dt);
        }
        lastCpu = cpu;
        lastSampleAt = t;
    }

    private boolean matches(Process p) {
        if (filter.isEmpty()) return true;
        return p.getName().toLowerCase(Locale.ROOT).contains(filter) || p.getCmdline().toLowerCase(Locale.ROOT).contains(filter)
                || p.getPackage().toLowerCase(Locale.ROOT).contains(filter) || String.valueOf(p.getPid()).equals(filter);
    }

    private Comparator<Process> comparator() {
        Comparator<Process> byPid = Comparator.comparingInt(Process::getPid);
        switch (sort) {
            case SORT_CPU:
                // Live: CPU % over the last interval; otherwise total CPU time.
                return Comparator.comparingDouble((Process p) -> cpuRate.isEmpty() ? (double) p.getCpuMs() : cpuRate.getOrDefault(p.getPid(), 0.0))
                        .reversed().thenComparing(byPid);
            case SORT_MEM:
                return Comparator.comparingLong(Process::getRssKb).reversed().thenComparing(byPid);
            case SORT_NAME:
                return Comparator.comparing((Process p) -> displayName(p).toLowerCase(Locale.ROOT)).thenComparing(byPid);
            default:
                return byPid;
        }
    }

    /** Filters and sorts {@link #all} into the rows (flat, or as a tree keeping matching branches). */
    private void apply() {
        if (adapter == null) return;
        shown.clear();
        depth.clear();
        long rss = 0;
        List<Process> visible = new ArrayList<>();
        for (Process p : all) {
            if (!kernel && p.getKernelThread()) continue;
            visible.add(p);
        }
        if (!tree) {
            for (Process p : visible) {
                if (!matches(p)) continue;
                shown.add(p);
                depth.add(0);
            }
            shown.sort(comparator());
        } else {
            Map<Integer, Process> byPid = new HashMap<>();
            Map<Integer, List<Process>> kids = new HashMap<>();
            for (Process p : visible) byPid.put(p.getPid(), p);
            List<Process> roots = new ArrayList<>();
            for (Process p : visible) {
                if (byPid.containsKey(p.getPpid()) && p.getPpid() != p.getPid()) kids.computeIfAbsent(p.getPpid(), x -> new ArrayList<>()).add(p);
                else roots.add(p);
            }
            // Keep a process if it or a descendant matches (like `rhizome process tree --filter`).
            Set<Integer> keep = new HashSet<>();
            for (Process p : visible) {
                if (!matches(p)) continue;
                Process q = p;
                int guard = 0;
                while (q != null && keep.add(q.getPid()) && guard++ < 1000) q = byPid.get(q.getPpid());
            }
            Comparator<Process> cmp = comparator();
            roots.sort(cmp);
            for (Process r : roots) walk(r, 0, kids, keep, cmp);
        }
        for (Process p : shown) rss += p.getRssKb();
        adapter.notifyDataSetChanged();
        info.setText(shown.size() + " processes · " + Ui.kb(rss) + " resident"
                + (live ? " · live, every 2 s" : "") + (sort == SORT_CPU && cpuRate.isEmpty() ? " · CPU = total time (turn on Live for %)" : ""));
    }

    private void walk(Process p, int d, Map<Integer, List<Process>> kids, Set<Integer> keep, Comparator<Process> cmp) {
        if (!keep.contains(p.getPid()) || d > 64) return;
        shown.add(p);
        depth.add(d);
        List<Process> k = kids.get(p.getPid());
        if (k == null) return;
        k.sort(cmp);
        for (Process c : k) walk(c, d + 1, kids, keep, cmp);
    }

    static String displayName(Process p) {
        if (!p.getCmdline().isEmpty()) return p.getCmdline();
        if (!p.getPackage().isEmpty()) return p.getPackage();
        return p.getName().isEmpty() ? "?" : "[" + p.getName() + "]";
    }

    private static String cpuTime(long ms) {
        long s = ms / 1000;
        return String.format(Locale.US, "%d:%02d.%02d", s / 60, s % 60, (ms % 1000) / 10);
    }

    private final class Adapter extends BaseAdapter {
        @Override
        public int getCount() {
            return shown.size();
        }

        @Override
        public Object getItem(int position) {
            return shown.get(position);
        }

        @Override
        public long getItemId(int position) {
            return shown.get(position).getPid();
        }

        @Override
        public View getView(int position, View convert, ViewGroup parent) {
            LinearLayout row;
            TextView title, sub;
            if (convert instanceof LinearLayout) {
                row = (LinearLayout) convert;
                title = (TextView) row.getChildAt(0);
                sub = (TextView) row.getChildAt(1);
            } else {
                row = Ui.vertical(a);
                title = Ui.bold(a, "", 14);
                title.setSingleLine(true);
                title.setEllipsize(android.text.TextUtils.TruncateAt.END);
                sub = Ui.muted(a, "", 12);
                row.addView(title);
                row.addView(sub);
            }
            Process p = shown.get(position);
            int d = depth.get(position);
            row.setPadding(dp(12) * Math.min(d, 8), dp(6), 0, dp(6));
            title.setText((d > 0 ? "└ " : "") + displayName(p));
            Double rate = cpuRate.get(p.getPid());
            String cpu = rate != null ? String.format(Locale.US, "%.1f%% CPU", rate) : cpuTime(p.getCpuMs()) + " CPU";
            sub.setText("pid " + p.getPid() + " · uid " + p.getUid() + " · " + Ui.kb(p.getRssKb()) + " · " + cpu
                    + (p.getState().isEmpty() ? "" : " · " + p.getState()));
            return row;
        }
    }

    // ---- detail

    private void openDetail(int pid) {
        detailPid = pid;
        ScrollView s = new ScrollView(a);
        LinearLayout c = Ui.page(a);
        s.addView(c);
        frame.removeAllViews();
        frame.addView(s);
        Button backBtn = Ui.flat(a, "‹  All processes");
        backBtn.setOnClickListener(v -> back());
        c.addView(backBtn, Ui.wrap());
        c.addView(Ui.muted(a, "Loading process " + pid + "…", 14));
        call(cl -> Daemon.processInfo(cl, pid), (h, d) -> renderDetail(c, d), e -> {
            c.addView(Ui.colored(a, Daemon.explain(e), 14, Ui.RED));
        });
    }

    private void renderDetail(LinearLayout c, ProcessDetail d) {
        while (c.getChildCount() > 1) c.removeViewAt(1);
        Process p = d.getProcess();
        c.addView(Ui.bold(a, displayName(p), 18));
        if (!p.getPackage().isEmpty()) c.addView(Ui.muted(a, Daemon.label(a, p.getPackage()) + " · " + p.getPackage(), 13));
        LinearLayout card = Ui.card(a, null);
        c.addView(card);
        Ui.row(card, "PID / PPID", p.getPid() + " / " + p.getPpid());
        Ui.row(card, "UID", String.valueOf(p.getUid()));
        Ui.row(card, "Name", p.getName());
        Ui.row(card, "State", p.getState() + (p.getKernelThread() ? " (kernel thread)" : ""));
        Ui.row(card, "Memory", Ui.kb(p.getRssKb()) + " resident · " + Ui.kb(d.getVmSizeKb()) + " virtual");
        Ui.row(card, "Threads", String.valueOf(p.getThreads()));
        Ui.row(card, "CPU time", cpuTime(p.getCpuMs()));
        Ui.row(card, "Started", Ui.time(p.getStartMs()));
        Ui.row(card, "OOM adj", String.valueOf(d.getOomScoreAdj()));
        Ui.row(card, "Open files", String.valueOf(d.getFdCount()));
        Ui.row(card, "Executable", d.getExe());
        Ui.row(card, "Directory", d.getCwd());
        Ui.row(card, "SELinux", p.getSelinuxContext());
        if (!p.getCmdline().isEmpty()) Ui.row(card, "Command", p.getCmdline());

        c.addView(Ui.header(a, "Actions"));
        LinearLayout sig = Ui.horizontal(a);
        int[] which = {0};
        Spinner sp = Ui.spinner(a, SIGNALS, 0, i -> which[0] = i);
        sig.addView(sp, Ui.weight(1f));
        Button send = Ui.secureButton(a, "Send signal");
        send.setOnClickListener(v -> signal(p, SIGNALS[which[0]]));
        sig.addView(send, Ui.wrap());
        c.addView(sig, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        c.addView(Ui.muted(a, "TERM asks the process to exit, KILL ends it at once, STOP / CONT pause and resume it. "
                + "The daemon only signals app processes.", 12));
        if (!p.getPackage().isEmpty()) {
            Button stop = Ui.secureButton(a, "Force stop " + Daemon.label(a, p.getPackage()));
            stop.setOnClickListener(v -> Apps.forceStop(a, p.getPackage(), this::refreshDetail));
            c.addView(stop, Ui.wrap());
        }
    }

    private void refreshDetail() {
        if (detailPid != null) openDetail(detailPid);
    }

    private void signal(Process p, String sig) {
        boolean kill = sig.equals("KILL") || sig.equals("TERM") || sig.equals("STOP");
        Ui.confirm(a, "Send " + sig + "?", "Send SIG" + sig + " to " + displayName(p) + " (pid " + p.getPid() + ")?",
                "Send " + sig, kill, () -> a.job(Daemon.caps("process.control"), Daemon.TIMEOUT_MS,
                        c -> Daemon.processSignal(c, p.getPid(), sig), (h, r) -> {
                            Ui.toast(a, "Sent SIG" + r.getSignal() + " to " + r.getName() + " (" + r.getPid() + ")");
                            refreshDetail();
                        }, e -> Ui.error(a, "Signal not sent", e)));
    }
}
