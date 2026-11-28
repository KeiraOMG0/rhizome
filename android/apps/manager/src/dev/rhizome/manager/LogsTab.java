package dev.rhizome.manager;

import android.graphics.Typeface;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.AdapterView;
import android.widget.ArrayAdapter;
import android.widget.BaseAdapter;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.ScrollView;
import android.widget.Spinner;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import java.util.Locale;

import dev.rhizome.proto.Protocol.Process;

/** Read-only views: the daemon's logs (logs.read, streamed) and the process list (process.list). */
final class LogsTab extends MainActivity.Tab {
    private static final String[] LOGS = {"daemon", "crash", "supervisor", "operations", "helper"};
    private static final int MAX_LINES = 500;
    private static final int SORT_MEMORY = 0, SORT_NAME = 1, SORT_PID = 2;

    private boolean showProcesses;
    private Button logsBtn, procsBtn;
    private FrameLayout page;
    private View logsView, procsView;

    // logs
    private int logIndex;
    private TextView logInfo, logText;
    private ScrollView logScroll;

    // processes
    private final List<Process> all = new ArrayList<>();
    private final List<Process> shown = new ArrayList<>();
    private int sort = SORT_MEMORY;
    private final Button[] sortBtns = new Button[3];
    private CheckBox kernelThreads;
    private TextView procInfo;
    private ProcessAdapter adapter;

    LogsTab(MainActivity a) {
        super(a);
    }

    @Override
    View build() {
        LinearLayout root = Ui.vertical(a);
        LinearLayout seg = new LinearLayout(a);
        seg.setPadding(dp(8), dp(4), dp(8), 0);
        logsBtn = Ui.flat(a, "Logs");
        procsBtn = Ui.flat(a, "Processes");
        logsBtn.setOnClickListener(v -> mode(false));
        procsBtn.setOnClickListener(v -> mode(true));
        seg.addView(logsBtn, Ui.weight(1f));
        seg.addView(procsBtn, Ui.weight(1f));
        root.addView(seg, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        root.addView(Ui.divider(a));
        page = new FrameLayout(a);
        root.addView(page, new LinearLayout.LayoutParams(Ui.MATCH, 0, 1f));
        logsView = buildLogs();
        procsView = buildProcesses();
        show(false);
        return root;
    }

    @Override
    void refresh() {
        if (showProcesses) loadProcesses();
        else loadLog();
    }

    private void mode(boolean processes) {
        if (processes == showProcesses) return;
        show(processes);
        refresh();
    }

    private void show(boolean processes) {
        showProcesses = processes;
        page.removeAllViews();
        page.addView(processes ? procsView : logsView, new FrameLayout.LayoutParams(Ui.MATCH, Ui.MATCH));
        logsBtn.setTypeface(processes ? Typeface.DEFAULT : Typeface.DEFAULT_BOLD);
        procsBtn.setTypeface(processes ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
        logsBtn.setAlpha(processes ? 0.6f : 1f);
        procsBtn.setAlpha(processes ? 1f : 0.6f);
    }

    // ---- logs

    private View buildLogs() {
        LinearLayout v = Ui.vertical(a);
        v.setPadding(dp(16), dp(8), dp(16), 0);
        LinearLayout controls = new LinearLayout(a);
        controls.setGravity(Gravity.CENTER_VERTICAL);
        Spinner pick = new Spinner(a);
        ArrayAdapter<String> names = new ArrayAdapter<>(a, android.R.layout.simple_spinner_item, LOGS);
        names.setDropDownViewResource(android.R.layout.simple_spinner_dropdown_item);
        pick.setAdapter(names);
        pick.setSelection(logIndex);
        pick.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener() {
            @Override
            public void onItemSelected(AdapterView<?> parent, View view, int position, long id) {
                if (position == logIndex) return; // also swallows the initial callback
                logIndex = position;
                loadLog();
            }

            @Override
            public void onNothingSelected(AdapterView<?> parent) {}
        });
        controls.addView(pick, Ui.weight(1f));
        Button refresh = Ui.button(a, "Refresh");
        refresh.setOnClickListener(x -> loadLog());
        controls.addView(refresh, Ui.wrap());
        v.addView(controls, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        logInfo = Ui.muted(a, "", 12);
        v.addView(logInfo);
        logScroll = new ScrollView(a);
        logText = Ui.text(a, "", 11);
        logText.setTypeface(Typeface.MONOSPACE);
        logText.setTextIsSelectable(true);
        logText.setPadding(0, dp(8), 0, dp(16));
        logScroll.addView(logText);
        v.addView(logScroll, new LinearLayout.LayoutParams(Ui.MATCH, 0, 1f));
        return v;
    }

    private void loadLog() {
        String log = LOGS[logIndex];
        logInfo.setText("Loading the " + log + " log…");
        call(c -> Daemon.readLog(c, log, MAX_LINES), (h, t) -> {
            if (!log.equals(LOGS[logIndex])) return; // another log was picked meanwhile
            if (t.files.isEmpty()) {
                logInfo.setText("The " + log + " log is empty or does not exist yet.");
                logText.setText("");
                return;
            }
            logInfo.setText(String.join(" + ", t.files) + " · " + Ui.bytes(t.totalBytes)
                    + (t.cut ? " · last " + t.lines + " lines" : " · " + t.lines + " lines"));
            logText.setText(t.text);
            logScroll.post(() -> logScroll.fullScroll(View.FOCUS_DOWN));
        }, e -> {
            if (!log.equals(LOGS[logIndex])) return;
            logInfo.setText(Daemon.explain(e));
            logText.setText("");
        });
    }

    // ---- processes

    private View buildProcesses() {
        LinearLayout v = Ui.vertical(a);
        v.setPadding(dp(16), dp(8), dp(16), 0);
        LinearLayout sortRow = new LinearLayout(a);
        sortRow.setGravity(Gravity.CENTER_VERTICAL);
        sortRow.addView(Ui.muted(a, "Sort:", 14), Ui.wrap());
        String[] labels = {"Memory", "Name", "PID"};
        for (int i = 0; i < labels.length; i++) {
            final int s = i;
            Button b = Ui.flat(a, labels[i]);
            b.setOnClickListener(x -> {
                sort = s;
                apply();
            });
            sortRow.addView(b, Ui.weight(1f));
            sortBtns[i] = b;
        }
        v.addView(sortRow, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));

        LinearLayout row2 = new LinearLayout(a);
        row2.setGravity(Gravity.CENTER_VERTICAL);
        kernelThreads = new CheckBox(a);
        kernelThreads.setText("Kernel threads");
        kernelThreads.setOnCheckedChangeListener((x, on) -> apply());
        row2.addView(kernelThreads, Ui.weight(1f));
        Button refresh = Ui.button(a, "Refresh");
        refresh.setOnClickListener(x -> loadProcesses());
        row2.addView(refresh, Ui.wrap());
        v.addView(row2, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));

        procInfo = Ui.muted(a, "", 12);
        v.addView(procInfo);
        ListView list = new ListView(a);
        adapter = new ProcessAdapter();
        list.setAdapter(adapter);
        v.addView(list, new LinearLayout.LayoutParams(Ui.MATCH, 0, 1f));
        markSort();
        return v;
    }

    private void loadProcesses() {
        procInfo.setText("Loading processes…");
        call(Daemon::processes, (h, l) -> {
            all.clear();
            all.addAll(l.getProcessesList());
            apply();
        }, e -> {
            all.clear();
            apply();
            procInfo.setText(Daemon.explain(e));
        });
    }

    /** Filters and sorts {@link #all} into {@link #shown}. */
    private void apply() {
        markSort();
        shown.clear();
        boolean kthreads = kernelThreads.isChecked();
        long rss = 0;
        for (Process p : all) {
            if (!kthreads && p.getKernelThread()) continue;
            shown.add(p);
            rss += p.getRssKb();
        }
        Comparator<Process> byPid = Comparator.comparingInt(Process::getPid);
        switch (sort) {
            case SORT_MEMORY:
                shown.sort(Comparator.comparingLong(Process::getRssKb).reversed().thenComparing(byPid));
                break;
            case SORT_NAME:
                shown.sort(Comparator.comparing((Process p) -> displayName(p).toLowerCase(Locale.ROOT)).thenComparing(byPid));
                break;
            default:
                shown.sort(byPid);
        }
        adapter.notifyDataSetChanged();
        procInfo.setText(shown.size() + " processes · " + Ui.bytes(rss * 1024) + " resident in total");
    }

    private void markSort() {
        for (int i = 0; i < sortBtns.length; i++) {
            sortBtns[i].setTypeface(i == sort ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
            sortBtns[i].setAlpha(i == sort ? 1f : 0.6f);
        }
    }

    private static String displayName(Process p) {
        if (!p.getPackage().isEmpty()) return p.getPackage();
        return p.getName().isEmpty() ? "?" : p.getName();
    }

    private final class ProcessAdapter extends BaseAdapter {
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
                row.setPadding(0, dp(6), 0, dp(6));
                title = Ui.bold(a, "", 14);
                sub = Ui.muted(a, "", 12);
                row.addView(title);
                row.addView(sub);
            }
            Process p = shown.get(position);
            String name = displayName(p);
            title.setText(name.equals(p.getName()) || p.getName().isEmpty() ? name : name + "  (" + p.getName() + ")");
            sub.setText("pid " + p.getPid() + " · uid " + p.getUid() + " · " + Ui.bytes(p.getRssKb() * 1024)
                    + (p.getState().isEmpty() ? "" : " · " + p.getState()));
            return row;
        }
    }
}
