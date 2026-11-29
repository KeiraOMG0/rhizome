package dev.rhizome.manager;

import android.app.AlertDialog;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.List;

import dev.rhizome.proto.Protocol.HelloResponse;
import dev.rhizome.proto.Protocol.SourceList;
import dev.rhizome.proto.Protocol.TopicSources;

/**
 * Source management, like {@code rhizome device sources [set|reset]}: for every diagnostics
 * topic the chain in effect, the sources available on this device and who configured it;
 * change the chain (diag.sources.set, grants.manage, which the manager holds), reset it to
 * config/default, or ask one source once (like {@code --source}).
 */
final class SourcesTab extends MainActivity.Tab {
    private LinearLayout content;

    SourcesTab(MainActivity a) {
        super(a);
    }

    @Override
    View build() {
        ScrollView s = new ScrollView(a);
        content = Ui.page(a);
        content.addView(Ui.muted(a, "Loading…", 14));
        s.addView(content);
        return s;
    }

    @Override
    void refresh() {
        view();
        call(c -> Daemon.diag(c, "sources").getDiagSources(), this::render, e -> {
            content.removeAllViews();
            content.addView(Ui.colored(a, Daemon.unsupported(e) ? "Source chains need a newer Rhizome module. Update the module."
                    : Daemon.explain(e), 14, Ui.AMBER));
        });
    }

    private void render(HelloResponse h, SourceList l) {
        content.removeAllViews();
        content.addView(Ui.header(a, "Diagnostics sources"));
        content.addView(Ui.muted(a, "Each topic is read from its sources in order; the first that answers wins. "
                + "A changed chain is stored on the device and overrides the daemon config.", 13));
        for (TopicSources t : l.getTopicsList()) {
            LinearLayout c = Ui.card(a, DiagCards.title(t.getTopic()));
            Ui.row(c, "Chain", t.getChainCount() == 0 ? "?" : String.join(" → ", t.getChainList()));
            Ui.row(c, "Available", String.join(", ", t.getAvailableList()));
            Ui.row(c, "Set by", t.getConfiguredBy().isEmpty() ? "default" : t.getConfiguredBy());
            LinearLayout b = Ui.horizontal(a);
            Button change = Ui.flat(a, "Change");
            change.setFilterTouchesWhenObscured(true);
            change.setOnClickListener(v -> change(t));
            b.addView(change, Ui.wrap());
            if ("runtime".equals(t.getConfiguredBy())) {
                Button reset = Ui.flat(a, "Reset");
                reset.setFilterTouchesWhenObscured(true);
                reset.setOnClickListener(v -> Ui.confirm(a, "Reset " + t.getTopic() + "?",
                        "Go back to the chain from the daemon config (or the default)?", "Reset", false,
                        () -> set(t.getTopic(), new ArrayList<>())));
                b.addView(reset, Ui.wrap());
            }
            Button ask = Ui.flat(a, "Ask one source");
            ask.setOnClickListener(v -> askOne(t));
            b.addView(ask, Ui.wrap());
            c.addView(b);
            content.addView(c);
        }
        Button r = Ui.button(a, "Refresh");
        r.setOnClickListener(v -> refresh());
        content.addView(r, Ui.wrap());
    }

    /** Build a new chain by tapping sources in order. */
    private void change(TopicSources t) {
        List<String> chain = new ArrayList<>();
        LinearLayout box = Ui.vertical(a);
        int p = dp(20);
        box.setPadding(p, dp(8), p, 0);
        box.addView(Ui.muted(a, "Tap sources in the order to try them:", 13));
        TextView now = Ui.bold(a, "(empty)", 15);
        now.setPadding(0, dp(8), 0, dp(8));
        box.addView(now);
        LinearLayout buttons = Ui.vertical(a);
        for (String s : t.getAvailableList()) {
            Button b = Ui.flat(a, s);
            b.setOnClickListener(v -> {
                if (chain.contains(s)) return;
                chain.add(s);
                now.setText(String.join(" → ", chain));
                b.setEnabled(false);
            });
            buttons.addView(b, Ui.wrap());
        }
        box.addView(buttons);
        Button clear = Ui.flat(a, "Start over");
        clear.setOnClickListener(v -> {
            chain.clear();
            now.setText("(empty)");
            for (int i = 0; i < buttons.getChildCount(); i++) buttons.getChildAt(i).setEnabled(true);
        });
        box.addView(clear, Ui.wrap());
        ScrollView s = new ScrollView(a);
        s.addView(box);
        if (Ui.gone(a)) return;
        AlertDialog d = new AlertDialog.Builder(a)
                .setTitle("Chain for " + t.getTopic())
                .setView(s)
                .setNegativeButton("Cancel", null)
                .setPositiveButton("Save", (x, w) -> {
                    if (chain.isEmpty()) {
                        Ui.toast(a, "Pick at least one source (or use Reset)");
                        return;
                    }
                    set(t.getTopic(), new ArrayList<>(chain));
                })
                .create();
        d.setOnShowListener(x -> d.getButton(AlertDialog.BUTTON_POSITIVE).setFilterTouchesWhenObscured(true));
        d.show();
    }

    private void set(String topic, List<String> chain) {
        call(c -> Daemon.setSources(c, topic, chain), (h, l) -> {
            Ui.toast(a, chain.isEmpty() ? topic + " reset" : topic + ": " + String.join(" → ", chain));
            render(h, l);
        }, e -> Ui.error(a, "Chain not changed", e));
    }

    /** Ask one source once and show its answer (rhizome device <topic> --source <s>). */
    private void askOne(TopicSources t) {
        String[] names = t.getAvailableList().toArray(new String[0]);
        if (names.length == 0 || Ui.gone(a)) return;
        new AlertDialog.Builder(a)
                .setTitle("Ask which source for " + t.getTopic() + "?")
                .setItems(names, (d, w) -> {
                    String src = names[w];
                    call(c -> Daemon.diag(c, t.getTopic(), src, ""), (h, r) -> {
                        ScrollView sv = new ScrollView(a);
                        LinearLayout box = Ui.page(a);
                        box.addView(DiagCards.card(a, t.getTopic(), r, null));
                        sv.addView(box);
                        if (!Ui.gone(a)) new AlertDialog.Builder(a).setTitle(t.getTopic() + " from " + src).setView(sv).setPositiveButton("OK", null).show();
                    }, e -> Ui.error(a, src + " did not answer", e));
                })
                .show();
    }
}
