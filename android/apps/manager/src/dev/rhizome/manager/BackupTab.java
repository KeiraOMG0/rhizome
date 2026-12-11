package dev.rhizome.manager;

import android.view.View;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;

import dev.rhizome.proto.Protocol.AppList;
import dev.rhizome.proto.Protocol.AppSummary;
import dev.rhizome.proto.Protocol.UserEntry;
import dev.rhizome.proto.Protocol.UserList;

/**
 * More > Backup & restore: pick user apps (search, multi-select) and options, back them up into a
 * folder; or pick .rzb files and restore them (docs/BACKUP.md). The flows live in {@link Backups}.
 */
final class BackupTab extends MainActivity.Tab {
    private final Set<String> selected = new LinkedHashSet<>();
    private final List<AppSummary> apps = new ArrayList<>();
    private LinearLayout list;
    private TextView status, count;
    private String filter = "";
    private CheckBox external, obb, cache, noStop;
    /** Android user the screen works on (multi-user); 0 unless the daemon lists other users. */
    private int user;
    private LinearLayout userBox;

    BackupTab(MainActivity a) {
        super(a);
    }

    @Override
    View build() {
        ScrollView scroll = new ScrollView(a);
        LinearLayout c = Ui.page(a);

        LinearLayout restore = Ui.card(a, "Restore");
        restore.addView(Ui.muted(a, "Pick one or more .rzb backups. You see what each contains before anything changes.", 13));
        Button pick = Ui.secureButton(a, "Pick backups to restore…");
        pick.setOnClickListener(v -> Backups.restore(a, user));
        restore.addView(pick, Ui.wrap());
        userBox = Ui.vertical(a);
        c.addView(userBox);
        c.addView(restore);

        LinearLayout opts = Ui.card(a, "Back up");
        opts.addView(Ui.muted(a, "APKs and app data (internal storage). Rhizome, root managers and system apps are not offered.", 13));
        external = Ui.check(a, "Include Android/data (shared storage)", false);
        obb = Ui.check(a, "Include Android/obb (game data, can be large)", false);
        cache = Ui.check(a, "Include caches", false);
        noStop = Ui.check(a, "Do not force-stop the apps (data may be inconsistent)", false);
        opts.addView(external);
        opts.addView(obb);
        opts.addView(cache);
        opts.addView(noStop);
        LinearLayout bar = Ui.horizontal(a);
        count = Ui.muted(a, "0 selected", 14);
        bar.addView(count, Ui.weight(1f));
        Button none = Ui.flat(a, "Clear");
        none.setOnClickListener(v -> {
            selected.clear();
            render();
        });
        bar.addView(none, Ui.wrap());
        // Like `rhizome backup --all-user`: every offered app (matching the search, if any).
        Button all = Ui.flat(a, "All");
        all.setOnClickListener(v -> {
            for (AppSummary s : apps) if (matches(s)) selected.add(s.getPackage());
            render();
        });
        bar.addView(all, Ui.wrap());
        Button go = Ui.secureButton(a, "Back up…");
        go.setOnClickListener(v -> {
            Backups.Options o = new Backups.Options();
            o.external = external.isChecked();
            o.obb = obb.isChecked();
            o.cache = cache.isChecked();
            o.noStop = noStop.isChecked();
            o.user = user;
            Backups.backup(a, new ArrayList<>(selected), o);
        });
        bar.addView(go, Ui.wrap());
        opts.addView(bar);
        c.addView(opts);

        EditText search = Ui.input(a, "Search apps");
        Ui.onText(search, s -> {
            filter = s.trim().toLowerCase(Locale.ROOT);
            render();
        });
        c.addView(search);
        status = Ui.muted(a, "Loading apps…", 14);
        c.addView(status);
        list = Ui.vertical(a);
        c.addView(list);
        scroll.addView(c);
        return scroll;
    }

    @Override
    void refresh() {
        final int u = user;
        call(Daemon.CAPS, Daemon.SLOW_MS, c -> {
            Object[] r = new Object[2];
            r[0] = AndroidUsers.list(c);
            r[1] = AndroidUsers.apps(c, u);
            return r;
        }, (h, r) -> {
            status.setVisibility(View.GONE);
            users((UserList) r[0]);
            load((AppList) r[1]);
        }, e -> {
            status.setVisibility(View.VISIBLE);
            status.setText(Daemon.explain(e));
            status.setTextColor(Ui.RED);
        });
    }

    /** The user picker, shown only when the device has more than one user. */
    private void users(UserList l) {
        userBox.removeAllViews();
        if (l == null || l.getUsersCount() < 2) return;
        List<UserEntry> us = l.getUsersList();
        String[] names = new String[us.size()];
        int sel = 0;
        for (int i = 0; i < us.size(); i++) {
            names[i] = AndroidUsers.label(us.get(i));
            if (us.get(i).getId() == user) sel = i;
        }
        LinearLayout card = Ui.card(a, "Android user");
        card.addView(Ui.muted(a, "Backups and restores act on this user's apps and data. A locked user's data cannot be read.", 13));
        card.addView(Ui.spinner(a, names, sel, i -> {
            int id = us.get(i).getId();
            if (id == user) return;
            user = id;
            selected.clear();
            refresh();
        }));
        userBox.addView(card);
    }

    private static boolean offered(String pkg, MainActivity a) {
        // The daemon refuses these anyway (docs/BACKUP.md); do not offer them.
        return !pkg.startsWith("dev.rhizome") && !pkg.equals(a.getPackageName()) && !pkg.equals("xyz.idlesys.adbbridge")
                && !pkg.equals("me.weishu.kernelsu") && !pkg.equals("com.topjohnwu.magisk") && !pkg.equals("me.bmax.apatch")
                && !pkg.equals("com.rifsxd.ksunext") && !pkg.startsWith("com.sukisu.");
    }

    private void load(AppList l) {
        apps.clear();
        for (AppSummary s : l.getAppsList()) {
            if (!s.getSystem() && offered(s.getPackage(), a)) apps.add(s);
        }
        apps.sort((x, y) -> label(x).compareToIgnoreCase(label(y)));
        render();
    }

    private static String label(AppSummary s) {
        return s.getLabel().isEmpty() ? s.getPackage() : s.getLabel();
    }

    private boolean matches(AppSummary s) {
        return filter.isEmpty() || s.getPackage().toLowerCase(Locale.ROOT).contains(filter) || label(s).toLowerCase(Locale.ROOT).contains(filter);
    }

    private void render() {
        if (list == null) return;
        list.removeAllViews();
        count.setText(selected.size() + " selected");
        int shown = 0;
        for (AppSummary s : apps) {
            String pkg = s.getPackage();
            if (!matches(s)) continue;
            if (++shown > 300) {
                list.addView(Ui.muted(a, "… refine the search to see more", 13));
                break;
            }
            CheckBox cb = Ui.check(a, label(s) + "\n" + pkg + "  " + s.getVersionName(), selected.contains(pkg));
            cb.setOnCheckedChangeListener((b, on) -> {
                if (on) selected.add(pkg);
                else selected.remove(pkg);
                count.setText(selected.size() + " selected");
            });
            list.addView(cb);
        }
        if (shown == 0 && !apps.isEmpty()) list.addView(Ui.muted(a, "No app matches.", 13));
    }
}
