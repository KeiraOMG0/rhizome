package dev.rhizome.manager;

import android.app.Activity;
import android.content.Context;
import android.graphics.Typeface;
import android.os.Bundle;
import android.view.View;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

import java.util.function.Consumer;

/**
 * The all-in-one manager: Home (daemon status, capabilities), Device (live performance and
 * diagnostics), Modules,
 * Apps (grants) and
 * Logs & processes, switched with a bottom bar. Every daemon call runs on Daemon's I/O thread;
 * results for a tab that is no longer shown (or a destroyed activity) are dropped.
 */
public final class MainActivity extends Activity {
    static final int HOME = 0, DEVICE = 1, MODULES = 2, APPS = 3, LOGS = 4;
    private static final String[] NAMES = {"Home", "Device", "Modules", "Apps", "Logs"};

    private FrameLayout body;
    private final Button[] bar = new Button[NAMES.length];
    private Tab[] tabs;
    private int current = -1;
    /** Bumped on every tab switch and on destroy: callbacks from before are ignored. */
    private int gen;
    /** Between onResume and onPause (live views poll only then). */
    private boolean resumed;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        LinearLayout root = Ui.vertical(this);
        root.setFitsSystemWindows(true);
        body = new FrameLayout(this);
        root.addView(body, new LinearLayout.LayoutParams(Ui.MATCH, 0, 1f));
        root.addView(Ui.divider(this));
        LinearLayout nav = new LinearLayout(this);
        nav.setOrientation(LinearLayout.HORIZONTAL);
        for (int i = 0; i < NAMES.length; i++) {
            final int idx = i;
            Button b = Ui.flat(this, NAMES[i]);
            b.setOnClickListener(v -> select(idx, true));
            nav.addView(b, Ui.weight(1f));
            bar[i] = b;
        }
        root.addView(nav, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        setContentView(root);

        tabs = new Tab[]{new HomeTab(this), new DeviceTab(this), new ModulesTab(this), new AppsTab(this), new LogsTab(this)};
        int tab = state != null ? state.getInt("tab", HOME) : HOME;
        select(tab >= 0 && tab < tabs.length ? tab : HOME, false); // onResume loads it
    }

    @Override
    protected void onResume() {
        super.onResume();
        resumed = true;
        tabs[current].refresh();
    }

    @Override
    protected void onPause() {
        resumed = false;
        super.onPause();
    }

    /** Whether {@code t} is the tab on screen right now (activity resumed, tab selected). */
    boolean showing(Tab t) {
        return resumed && current >= 0 && tabs[current] == t && !isFinishing() && !isDestroyed();
    }

    @Override
    protected void onSaveInstanceState(Bundle out) {
        super.onSaveInstanceState(out);
        out.putInt("tab", current);
    }

    @Override
    protected void onDestroy() {
        gen++;
        super.onDestroy();
    }

    void select(int idx, boolean load) {
        if (idx == current) {
            if (load) tabs[idx].refresh();
            return;
        }
        gen++;
        current = idx;
        body.removeAllViews();
        body.addView(tabs[idx].view(), new FrameLayout.LayoutParams(Ui.MATCH, Ui.MATCH));
        for (int i = 0; i < bar.length; i++) {
            bar[i].setSelected(i == idx);
            bar[i].setTypeface(i == idx ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
            bar[i].setAlpha(i == idx ? 1f : 0.6f);
        }
        if (load) tabs[idx].refresh();
    }

    @Override
    @SuppressWarnings("deprecation") // targetSdk 34 without enableOnBackInvokedCallback: still called
    public void onBackPressed() {
        if (tabs[current].back()) return;
        if (current != HOME) {
            select(HOME, true);
            return;
        }
        super.onBackPressed();
    }

    /** Runs a daemon call off the main thread; the callback runs only if this tab is still shown. */
    <T> void call(Daemon.Call<T> call, Daemon.Ok<T> ok, Consumer<Exception> failed) {
        final int g = gen;
        Daemon.run(call, Daemon.done((h, r) -> {
            if (live(g)) ok.ok(h, r);
        }, e -> {
            if (live(g)) failed.accept(e);
        }));
    }

    boolean live(int g) {
        return g == gen && !isFinishing() && !isDestroyed();
    }

    /** Also used by GrantPromptActivity. */
    static TextView text(Context ctx, String s, int sp) {
        return Ui.text(ctx, s, sp);
    }

    /** One section of the main screen. Its view is built once and kept across tab switches. */
    abstract static class Tab {
        final MainActivity a;
        private View view;

        Tab(MainActivity a) {
            this.a = a;
        }

        final View view() {
            if (view == null) view = build();
            return view;
        }

        abstract View build();

        /** (Re)loads the data from the daemon. */
        abstract void refresh();

        /** Handles Back inside the tab (e.g. leave a detail view); false = not handled. */
        boolean back() {
            return false;
        }

        <T> void call(Daemon.Call<T> call, Daemon.Ok<T> ok, Consumer<Exception> failed) {
            a.call(call, ok, failed);
        }

        int dp(int v) {
            return Ui.dp(a, v);
        }
    }
}
