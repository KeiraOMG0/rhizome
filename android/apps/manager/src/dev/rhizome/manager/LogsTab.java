package dev.rhizome.manager;

import android.content.Intent;
import android.graphics.Typeface;
import android.net.Uri;
import android.view.View;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Spinner;
import android.widget.TextView;

import java.io.OutputStream;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

import dev.rhizome.proto.Protocol.ModuleInfo;

/**
 * The device logs `rhizome logs` offers (logs.read, streamed): daemon, crash, supervisor,
 * device-operations, helper and module:&lt;package&gt; for every module, with tail size, search,
 * share (the shown text) and export (the whole log, through ACTION_CREATE_DOCUMENT). The host
 * logs of the CLI (operations, host) live on the computer and have no equivalent here.
 */
final class LogsTab extends MainActivity.Tab {
    private static final String[] FIXED = {"daemon", "crash", "supervisor", "operations", "helper", "shizuku-root", "shizuku-shell"};
    private static final String[] FIXED_LABELS = {"daemon", "crash", "supervisor", "device-operations", "helper", "shizuku-root", "shizuku-shell"};
    private static final int[] TAILS = {100, 500, 2000, 10000};

    private final List<String> logs = new ArrayList<>();
    private final List<String> labels = new ArrayList<>();
    private int logIndex;
    private int tailIndex = 1;
    private String filter = "";
    private String fullText = "";
    private LinearLayout root;
    private LinearLayout pickerRow;
    private TextView logInfo, logText;
    private ScrollView logScroll;

    LogsTab(MainActivity a) {
        super(a);
        for (int i = 0; i < FIXED.length; i++) {
            logs.add(FIXED[i]);
            labels.add(FIXED_LABELS[i]);
        }
    }

    /** Selects a log by its logs.read name (e.g. "module:com.example") and loads it. */
    void select(String log) {
        int i = logs.indexOf(log);
        if (i < 0) {
            logs.add(log);
            labels.add(log);
            i = logs.size() - 1;
        }
        logIndex = i;
        if (root != null) rebuildPicker();
    }

    @Override
    View build() {
        root = Ui.vertical(a);
        root.setPadding(dp(16), dp(4), dp(16), 0);
        pickerRow = Ui.horizontal(a);
        root.addView(pickerRow, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        rebuildPicker();

        LinearLayout row2 = Ui.horizontal(a);
        EditText search = Ui.input(a, "Search");
        Ui.onText(search, s -> {
            filter = s;
            show();
        });
        row2.addView(search, Ui.weight(1f));
        Button share = Ui.flat(a, "Share");
        share.setOnClickListener(v -> share());
        row2.addView(share, Ui.wrap());
        Button export = Ui.flat(a, "Export");
        export.setOnClickListener(v -> export());
        row2.addView(export, Ui.wrap());
        root.addView(row2, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));

        logInfo = Ui.muted(a, "", 12);
        root.addView(logInfo);
        logScroll = new ScrollView(a);
        logText = Ui.text(a, "", 11);
        logText.setTypeface(Typeface.MONOSPACE);
        logText.setTextIsSelectable(true);
        logText.setPadding(0, dp(8), 0, dp(16));
        logScroll.addView(logText);
        root.addView(logScroll, new LinearLayout.LayoutParams(Ui.MATCH, 0, 1f));
        return root;
    }

    private void rebuildPicker() {
        pickerRow.removeAllViews();
        Spinner pick = Ui.spinner(a, labels.toArray(new String[0]), logIndex, i -> {
            logIndex = i;
            loadLog();
        });
        pickerRow.addView(pick, Ui.weight(1f));
        String[] tails = new String[TAILS.length];
        for (int i = 0; i < TAILS.length; i++) tails[i] = "last " + TAILS[i];
        Spinner tail = Ui.spinner(a, tails, tailIndex, i -> {
            tailIndex = i;
            loadLog();
        });
        pickerRow.addView(tail, Ui.wrap());
        Button refresh = Ui.flat(a, "Reload");
        refresh.setOnClickListener(x -> loadLog());
        pickerRow.addView(refresh, Ui.wrap());
    }

    @Override
    void refresh() {
        view();
        loadModules();
        loadLog();
    }

    /** Adds module:<pkg> for every module (modules.list needs grants.manage, which the manager has). */
    private void loadModules() {
        call(Daemon::modules, (h, l) -> {
            boolean added = false;
            for (ModuleInfo m : l.getModulesList()) {
                String name = "module:" + m.getPackage();
                if (!logs.contains(name)) {
                    logs.add(name);
                    labels.add(name);
                    added = true;
                }
            }
            if (added) rebuildPicker();
        }, e -> { });
    }

    private void loadLog() {
        String log = logs.get(logIndex);
        int lines = TAILS[tailIndex];
        logInfo.setText("Loading the " + labels.get(logIndex) + " log…");
        call(c -> Daemon.readLog(c, log, lines), (h, t) -> {
            if (!log.equals(logs.get(logIndex))) return; // another log was picked meanwhile
            if (t.files.isEmpty()) {
                logInfo.setText("The " + labels.get(logIndex) + " log is empty or does not exist yet.");
                fullText = "";
                logText.setText("");
                return;
            }
            logInfo.setText(String.join(" + ", t.files) + " · " + Ui.bytes(t.totalBytes)
                    + (t.cut ? " · last " + t.lines + " lines" : " · " + t.lines + " lines"));
            fullText = t.text;
            show();
            logScroll.post(() -> logScroll.fullScroll(View.FOCUS_DOWN));
        }, e -> {
            if (!log.equals(logs.get(logIndex))) return;
            logInfo.setText(Daemon.explain(e));
            fullText = "";
            logText.setText("");
        });
    }

    /** The shown text: every line, or the lines containing the search text (ignoring case). */
    private String shown() {
        if (filter.isEmpty()) return fullText;
        String f = filter.toLowerCase(Locale.ROOT);
        StringBuilder sb = new StringBuilder();
        for (String line : fullText.split("\n", -1)) {
            if (line.toLowerCase(Locale.ROOT).contains(f)) sb.append(line).append('\n');
        }
        return sb.toString();
    }

    private void show() {
        String s = shown();
        logText.setText(s);
        if (!filter.isEmpty()) {
            int n = s.isEmpty() ? 0 : s.split("\n").length;
            logInfo.setText(n + " matching lines");
        }
    }

    private void share() {
        String s = shown();
        if (s.isEmpty()) {
            Ui.toast(a, "Nothing to share");
            return;
        }
        // Binder transactions are limited (~1 MB): share the end; Export saves the whole log.
        int max = 200_000;
        if (s.length() > max) s = s.substring(s.length() - max);
        Intent i = new Intent(Intent.ACTION_SEND);
        i.setType("text/plain");
        i.putExtra(Intent.EXTRA_SUBJECT, "Rhizome " + labels.get(logIndex) + " log");
        i.putExtra(Intent.EXTRA_TEXT, s);
        a.startActivity(Intent.createChooser(i, "Share log"));
    }

    private void export() {
        String log = logs.get(logIndex);
        String name = "rhizome-" + log.replace(':', '-') + ".log";
        a.createDocument("text/plain", name, uri -> save(log, uri));
    }

    private void save(String log, Uri uri) {
        Daemon.Job[] job = new Daemon.Job[1];
        Ui.Progress p = new Ui.Progress(a, "Exporting log", () -> job[0].cancel());
        p.update("Reading " + log + "…", 0, 0);
        job[0] = a.job(Daemon.CAPS, 60_000, c -> {
            try (OutputStream out = a.getContentResolver().openOutputStream(uri, "wt")) {
                if (out == null) throw new java.io.IOException("cannot open the document");
                return Daemon.exportLog(c, log, out);
            }
        }, (h, n) -> {
            p.dismiss();
            Ui.toast(a, "Saved " + Ui.bytes(n));
        }, e -> {
            p.dismiss();
            Files.deleteQuietly(a, uri);
            Ui.error(a, "Export failed", e);
        });
    }
}
