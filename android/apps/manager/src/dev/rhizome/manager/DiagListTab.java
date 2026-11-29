package dev.rhizome.manager;

import android.view.View;
import android.view.ViewGroup;
import android.widget.BaseAdapter;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.Spinner;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

import dev.rhizome.proto.Protocol.DiagMeta;
import dev.rhizome.proto.Protocol.Mount;
import dev.rhizome.proto.Protocol.Property;
import dev.rhizome.proto.Protocol.Response;
import dev.rhizome.proto.Protocol.Service;
import dev.rhizome.proto.Protocol.SourceList;
import dev.rhizome.proto.Protocol.TopicSources;

/**
 * A long diagnostics list with search: properties (rhizome device props), mounts
 * (rhizome device mounts) or services (rhizome device services). The whole list is read once
 * (diag.&lt;topic&gt;) and searched here; the source picker asks one source instead of the chain
 * (like --source).
 */
final class DiagListTab extends MainActivity.Tab {
    private final String topic;
    private final List<String[]> rows = new ArrayList<>(); // title, detail
    private final List<String[]> shown = new ArrayList<>();
    private final List<String> sources = new ArrayList<>();
    private String query = "";
    private String source = "";
    private TextView info;
    private LinearLayout sourceRow;
    private Adapter adapter;
    private boolean loaded;

    DiagListTab(MainActivity a, String topic) {
        super(a);
        this.topic = topic;
        sources.add("");
    }

    @Override
    View build() {
        LinearLayout v = Ui.vertical(a);
        v.setPadding(dp(16), 0, dp(16), 0);
        LinearLayout r = Ui.horizontal(a);
        EditText search = Ui.input(a, topic.equals("properties") ? "Search name or value" : topic.equals("mounts")
                ? "Search mount point, source, type" : "Search name or interface");
        Ui.onText(search, s -> {
            query = s.trim().toLowerCase(Locale.ROOT);
            apply();
        });
        r.addView(search, Ui.weight(1f));
        v.addView(r, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        sourceRow = Ui.horizontal(a);
        v.addView(sourceRow, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        rebuildSources();
        info = Ui.muted(a, "", 12);
        v.addView(info);
        ListView list = new ListView(a);
        adapter = new Adapter();
        list.setAdapter(adapter);
        v.addView(list, new LinearLayout.LayoutParams(Ui.MATCH, 0, 1f));
        return v;
    }

    private void rebuildSources() {
        sourceRow.removeAllViews();
        sourceRow.addView(Ui.muted(a, "Source", 14), Ui.wrap());
        String[] names = new String[sources.size()];
        for (int i = 0; i < names.length; i++) names[i] = sources.get(i).isEmpty() ? "chain (default)" : sources.get(i);
        Spinner sp = Ui.spinner(a, names, Math.max(0, sources.indexOf(source)), i -> {
            source = sources.get(i);
            load();
        });
        sourceRow.addView(sp, Ui.weight(1f));
        android.widget.Button reload = Ui.flat(a, "Reload");
        reload.setOnClickListener(x -> load());
        sourceRow.addView(reload, Ui.wrap());
    }

    @Override
    void refresh() {
        view();
        if (!loaded) load();
    }

    private static final class Result {
        Response r;
        SourceList sources;
    }

    private void load() {
        String src = source;
        info.setText("Reading " + topic + "…");
        call(c -> {
            Result res = new Result();
            res.r = Daemon.diag(c, topic, src, "");
            try {
                res.sources = Daemon.diag(c, "sources").getDiagSources();
            } catch (Exception ignored) {
                // picker keeps "chain" only
            }
            return res;
        }, (h, res) -> {
            loaded = true;
            if (res.sources != null) {
                for (TopicSources t : res.sources.getTopicsList()) {
                    if (!t.getTopic().equals(topic)) continue;
                    boolean added = false;
                    for (String s : t.getAvailableList()) {
                        if (!sources.contains(s)) {
                            sources.add(s);
                            added = true;
                        }
                    }
                    if (added) rebuildSources();
                }
            }
            fill(res.r);
        }, e -> {
            rows.clear();
            apply();
            info.setText(Daemon.unsupported(e) ? "Not provided by the installed Rhizome module. Update the module." : Daemon.explain(e));
        });
    }

    private DiagMeta meta;
    private String extra = "";

    private void fill(Response r) {
        rows.clear();
        extra = "";
        switch (r.getResultCase()) {
            case DIAG_PROPERTIES:
                meta = r.getDiagProperties().getMeta();
                for (Property p : r.getDiagProperties().getPropertiesList()) rows.add(new String[]{p.getName(), p.getValue()});
                if (r.getDiagProperties().getRedactedCount() > 0) {
                    extra = " · " + r.getDiagProperties().getRedactedCount() + " values withheld (identifiers)";
                }
                break;
            case DIAG_MOUNTS:
                meta = r.getDiagMounts().getMeta();
                for (Mount m : r.getDiagMounts().getMountsList()) {
                    rows.add(new String[]{m.getMountPoint(), m.getFsType() + (m.getReadOnly() ? " · ro" : " · rw") + " · " + m.getSource()
                            + "\n" + m.getOptions()});
                }
                break;
            case DIAG_SERVICES:
                meta = r.getDiagServices().getMeta();
                for (Service s : r.getDiagServices().getServicesList()) {
                    rows.add(new String[]{s.getName(), (s.getAlive() ? "alive" : "not responding") + (s.getInterface().isEmpty() ? "" : " · " + s.getInterface())});
                }
                break;
            default:
                meta = null;
        }
        apply();
    }

    private void apply() {
        if (adapter == null) return;
        shown.clear();
        for (String[] row : rows) {
            if (query.isEmpty() || row[0].toLowerCase(Locale.ROOT).contains(query) || row[1].toLowerCase(Locale.ROOT).contains(query)) shown.add(row);
        }
        adapter.notifyDataSetChanged();
        StringBuilder s = new StringBuilder(shown.size() + " of " + rows.size() + extra);
        if (meta != null && !meta.getSource().isEmpty()) s.append(" · source: ").append(meta.getSource());
        info.setText(s);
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
            return position;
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
                row.setPadding(0, dp(5), 0, dp(5));
                title = Ui.bold(a, "", 13);
                sub = Ui.text(a, "", 12);
                sub.setTypeface(android.graphics.Typeface.MONOSPACE);
                row.addView(title);
                row.addView(sub);
            }
            String[] r = shown.get(position);
            title.setText(r[0]);
            sub.setText(r[1].isEmpty() ? "(empty)" : r[1]);
            return row;
        }
    }
}
