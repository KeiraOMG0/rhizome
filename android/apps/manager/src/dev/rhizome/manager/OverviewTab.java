package dev.rhizome.manager;

import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;

import dev.rhizome.proto.Protocol.HelloResponse;

/**
 * Device overview: live performance summary (perf.snapshot every ~2 s while shown, see
 * {@link PerfCard}) above one card per diagnostics topic (diag.*), each with the source that
 * answered it.
 */
final class OverviewTab extends MainActivity.Tab {
    private LinearLayout content;
    private PerfCard perf;

    OverviewTab(MainActivity a) {
        super(a);
    }

    @Override
    View build() {
        ScrollView scroll = new ScrollView(a);
        LinearLayout page = Ui.page(a);
        perf = new PerfCard(a, this);
        page.addView(perf.view(), new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        content = Ui.vertical(a);
        content.addView(Ui.muted(a, "Reading device information…", 14));
        page.addView(content, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        scroll.addView(page);
        return scroll;
    }

    @Override
    void refresh() {
        view();
        perf.start();
        call(Daemon::diagnostics, this::render, this::renderError);
    }

    private void render(HelloResponse h, Daemon.Diagnostics d) {
        content.removeAllViews();
        if (d.tooOld()) {
            content.addView(Ui.colored(a, "The installed Rhizome module (" + h.getDaemonVersion()
                    + ") does not provide device diagnostics yet. Update the module.", 15, Ui.AMBER));
            addRefresh();
            return;
        }
        for (String t : Daemon.DIAG_TOPICS) content.addView(DiagCards.card(a, t, d.results.get(t), d.errors.get(t)));
        content.addView(Ui.muted(a, "Properties, mounts, services and the source chains have their own screens above.", 12));
        addRefresh();
    }

    private void renderError(Exception e) {
        content.removeAllViews();
        content.addView(Ui.colored(a, "●  Not connected", 18, Ui.RED));
        content.addView(Ui.text(a, Daemon.explain(e), 14));
        addRefresh();
    }

    private void addRefresh() {
        Button b = Ui.button(a, "Refresh");
        b.setOnClickListener(v -> refresh());
        LinearLayout.LayoutParams lp = Ui.wrap();
        lp.topMargin = dp(4);
        content.addView(b, lp);
    }
}
