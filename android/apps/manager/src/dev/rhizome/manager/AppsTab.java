package dev.rhizome.manager;

import android.content.Intent;
import android.net.Uri;
import android.provider.Settings;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.BaseAdapter;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.ScrollView;
import android.widget.Spinner;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import java.util.Locale;

import dev.rhizome.proto.Protocol.AppDetail;
import dev.rhizome.proto.Protocol.AppPermission;
import dev.rhizome.proto.Protocol.AppStorage;
import dev.rhizome.proto.Protocol.AppSummary;

/**
 * Installed apps, like {@code rhizome apps}: list (apps.list) with user / system / disabled
 * filters and search; detail (apps.info + apps.storage) with force stop, enable / disable,
 * uninstall, runtime permission grant / revoke; and installing an APK picked from storage
 * (fs.push upload + apps.install). Who may use Rhizome is under More > App access.
 */
final class AppsTab extends MainActivity.Tab {
    private static final int USER = 0, SYSTEM = 1, ALL = 2, DISABLED = 3;

    private final List<AppSummary> all = new ArrayList<>();
    private final List<AppSummary> shown = new ArrayList<>();
    private int filterKind = USER;
    private String query = "";
    private boolean loaded, loading;

    private FrameLayout frame;
    private View listView;
    private TextView info;
    private Adapter adapter;
    private String detail;

    AppsTab(MainActivity a) {
        super(a);
    }

    @Override
    View build() {
        frame = new FrameLayout(a);
        LinearLayout v = Ui.vertical(a);
        v.setPadding(dp(16), 0, dp(16), 0);
        EditText search = Ui.input(a, "Search apps");
        Ui.onText(search, s -> {
            query = s.trim().toLowerCase(Locale.ROOT);
            apply();
        });
        v.addView(search, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        LinearLayout r = Ui.horizontal(a);
        Spinner kind = Ui.spinner(a, new String[]{"User apps", "System apps", "All apps", "Disabled"}, filterKind, i -> {
            filterKind = i;
            apply();
        });
        r.addView(kind, Ui.weight(1f));
        Button install = Ui.flat(a, "Install APK");
        install.setOnClickListener(x -> Apps.install(a, this::reload));
        r.addView(install, Ui.wrap());
        Button refresh = Ui.flat(a, "Refresh");
        refresh.setOnClickListener(x -> reload());
        r.addView(refresh, Ui.wrap());
        v.addView(r, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        info = Ui.muted(a, "", 12);
        v.addView(info);
        ListView list = new ListView(a);
        adapter = new Adapter();
        list.setAdapter(adapter);
        list.setOnItemClickListener((p, view, pos, id) -> openDetail(shown.get(pos).getPackage()));
        v.addView(list, new LinearLayout.LayoutParams(Ui.MATCH, 0, 1f));
        listView = v;
        frame.addView(v);
        return frame;
    }

    @Override
    void refresh() {
        view();
        if (detail != null) openDetail(detail);
        else if (!loaded) reload();
    }

    @Override
    boolean back() {
        if (detail == null) return false;
        detail = null;
        frame.removeAllViews();
        frame.addView(listView);
        return true;
    }

    private void reload() {
        if (loading) return;
        loading = true;
        info.setText("Loading apps (labels for every package)…");
        call(Daemon.CAPS, Daemon.SLOW_MS, c -> Daemon.apps(c, true), (h, l) -> {
            loading = false;
            loaded = true;
            all.clear();
            all.addAll(l.getAppsList());
            all.sort(Comparator.comparing((AppSummary s) -> label(s).toLowerCase(Locale.ROOT)));
            apply();
            if (detail != null) openDetail(detail);
        }, e -> {
            loading = false;
            info.setText(Daemon.explain(e));
        });
    }

    private static String label(AppSummary s) {
        return s.getLabel().isEmpty() ? s.getPackage() : s.getLabel();
    }

    private void apply() {
        if (adapter == null) return;
        shown.clear();
        for (AppSummary s : all) {
            boolean ok;
            switch (filterKind) {
                case USER: ok = !s.getSystem(); break;
                case SYSTEM: ok = s.getSystem(); break;
                case DISABLED: ok = !s.getEnabled(); break;
                default: ok = true;
            }
            if (ok && !query.isEmpty()) {
                ok = s.getPackage().toLowerCase(Locale.ROOT).contains(query) || label(s).toLowerCase(Locale.ROOT).contains(query);
            }
            if (ok) shown.add(s);
        }
        adapter.notifyDataSetChanged();
        if (loaded) info.setText(shown.size() + " of " + all.size() + " apps");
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
            ImageView icon;
            TextView title, sub;
            if (convert instanceof LinearLayout) {
                row = (LinearLayout) convert;
                icon = (ImageView) row.getChildAt(0);
                LinearLayout t = (LinearLayout) row.getChildAt(1);
                title = (TextView) t.getChildAt(0);
                sub = (TextView) t.getChildAt(1);
            } else {
                row = Ui.horizontal(a);
                row.setPadding(0, dp(6), 0, dp(6));
                icon = new ImageView(a);
                row.addView(icon, new LinearLayout.LayoutParams(dp(36), dp(36)));
                LinearLayout t = Ui.vertical(a);
                t.setPadding(dp(12), 0, 0, 0);
                title = Ui.bold(a, "", 15);
                sub = Ui.muted(a, "", 12);
                t.addView(title);
                t.addView(sub);
                row.addView(t, Ui.weight(1f));
            }
            AppSummary s = shown.get(position);
            icon.setImageDrawable(Daemon.icon(a, s.getPackage()));
            title.setText(label(s));
            List<String> flags = new ArrayList<>();
            if (s.getSystem()) flags.add("system");
            if (!s.getEnabled()) flags.add("disabled");
            sub.setText(s.getPackage() + "  ·  " + s.getVersionName() + (flags.isEmpty() ? "" : "  ·  " + String.join(", ", flags)));
            sub.setTextColor(s.getEnabled() ? title.getCurrentTextColor() : Ui.AMBER);
            return row;
        }
    }

    // ---- detail

    /** Result of one detail session: apps.info, and apps.storage (which may fail on its own). */
    private static final class Detail {
        AppDetail info;
        AppStorage storage;
        Exception storageError;
    }

    private void openDetail(String pkg) {
        detail = pkg;
        ScrollView s = new ScrollView(a);
        LinearLayout c = Ui.page(a);
        s.addView(c);
        frame.removeAllViews();
        frame.addView(s);
        Button backBtn = Ui.flat(a, "‹  All apps");
        backBtn.setOnClickListener(v -> back());
        c.addView(backBtn, Ui.wrap());
        c.addView(Ui.muted(a, "Loading " + pkg + "…", 14));
        call(Daemon.CAPS, Daemon.SLOW_MS, cl -> {
            Detail d = new Detail();
            d.info = Daemon.appInfo(cl, pkg);
            try {
                d.storage = Daemon.appStorage(cl, pkg);
            } catch (Exception e) {
                d.storageError = e;
            }
            return d;
        }, (h, d) -> renderDetail(c, d), e -> c.addView(Ui.colored(a, Daemon.explain(e), 14, Ui.RED)));
    }

    private void again() {
        loaded = false; // the list may have changed too
        if (detail != null) openDetail(detail);
        reload();
    }

    private void renderDetail(LinearLayout c, Detail d) {
        while (c.getChildCount() > 1) c.removeViewAt(1);
        AppDetail info = d.info;
        AppSummary s = info.getSummary();
        String pkg = s.getPackage();

        LinearLayout head = Ui.horizontal(a);
        ImageView icon = new ImageView(a);
        icon.setImageDrawable(Daemon.icon(a, pkg));
        head.addView(icon, new LinearLayout.LayoutParams(dp(48), dp(48)));
        LinearLayout names = Ui.vertical(a);
        names.setPadding(dp(12), 0, 0, 0);
        names.addView(Ui.bold(a, label(s), 20));
        names.addView(Ui.muted(a, pkg, 12));
        head.addView(names, Ui.weight(1f));
        c.addView(head);

        LinearLayout card = Ui.card(a, null);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP);
        lp.topMargin = dp(12);
        lp.bottomMargin = dp(12);
        c.addView(card, lp);
        Ui.row(card, "Version", s.getVersionName() + " (" + s.getVersionCode() + ")");
        Ui.row(card, "UID", String.valueOf(s.getUid()));
        Ui.row(card, "SDK", "target " + info.getTargetSdk() + " · min " + info.getMinSdk());
        Ui.row(card, "Type", (s.getSystem() ? "system" : "user-installed") + (info.getDebuggable() ? " · debuggable" : ""));
        Ui.row(card, "State", (s.getEnabled() ? "enabled" : "disabled") + (info.getEnabledState().isEmpty() ? "" : " (" + info.getEnabledState() + ")"));
        Ui.row(card, "Installer", s.getInstaller().isEmpty() ? "unknown" : s.getInstaller());
        Ui.row(card, "Installed", Ui.time(s.getFirstInstallMs()));
        Ui.row(card, "Updated", Ui.time(s.getLastUpdateMs()));
        Ui.row(card, "Data", info.getDataDir());
        Ui.row(card, "APKs", String.join("\n", info.getApkPathsList()));
        if (info.getSigningCertSha256Count() > 0) Ui.row(card, "Signer SHA-256", String.join("\n", info.getSigningCertSha256List()));

        LinearLayout st = Ui.card(a, "Storage");
        c.addView(st);
        if (d.storage != null) {
            AppStorage x = d.storage;
            Ui.row(st, "App", Ui.bytes(x.getAppBytes()));
            Ui.row(st, "Data", Ui.bytes(x.getDataBytes()));
            Ui.row(st, "Cache", Ui.bytes(x.getCacheBytes()));
            if (x.getExternalCacheBytes() > 0) Ui.row(st, "External cache", Ui.bytes(x.getExternalCacheBytes()));
            Ui.row(st, "Total", Ui.bytes(x.getAppBytes() + x.getDataBytes()));
        } else {
            st.addView(Ui.colored(a, Daemon.explain(d.storageError), 13, Ui.AMBER));
        }

        c.addView(Ui.header(a, "Actions"));
        LinearLayout row1 = Ui.horizontal(a);
        Button stop = Ui.secureButton(a, "Force stop");
        stop.setOnClickListener(v -> Apps.forceStop(a, pkg, this::again));
        row1.addView(stop, Ui.weight(1f));
        Button en = Ui.secureButton(a, s.getEnabled() ? "Disable" : "Enable");
        en.setOnClickListener(v -> Apps.setEnabled(a, pkg, !s.getEnabled(), this::again));
        row1.addView(en, Ui.weight(1f));
        c.addView(row1, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        LinearLayout row2 = Ui.horizontal(a);
        Button un = Ui.secureButton(a, "Uninstall");
        un.setTextColor(Ui.RED);
        un.setOnClickListener(v -> Apps.uninstall(a, pkg, () -> {
            back();
            loaded = false;
            reload();
        }));
        row2.addView(un, Ui.weight(1f));
        Button settings = Ui.button(a, "Android settings");
        settings.setOnClickListener(v -> {
            try {
                a.startActivity(new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:" + pkg)));
            } catch (RuntimeException e) {
                Ui.toast(a, "Settings not available");
            }
        });
        row2.addView(settings, Ui.weight(1f));
        c.addView(row2, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        Button backup = Ui.secureButton(a, "Back up");
        backup.setOnClickListener(v -> Backups.backup(a, java.util.Collections.singletonList(pkg), new Backups.Options()));
        c.addView(backup, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        if (Apps.isSelf(a, pkg)) c.addView(Ui.muted(a, "This is the manager itself: it will not stop, disable or uninstall itself.", 12));

        c.addView(Ui.header(a, "Permissions (" + info.getPermissionsCount() + ")"));
        c.addView(Ui.muted(a, "Grant / revoke works for runtime permissions; the daemon refuses others and says why.", 12));
        for (AppPermission p : info.getPermissionsList()) {
            LinearLayout r = Ui.horizontal(a);
            r.setPadding(0, dp(4), 0, dp(4));
            LinearLayout t = Ui.vertical(a);
            String shortName = p.getName().startsWith("android.permission.") ? p.getName().substring(19) : p.getName();
            t.addView(Ui.text(a, shortName, 14));
            t.addView(p.getGranted() ? Ui.colored(a, "granted", 12, Ui.GREEN) : Ui.muted(a, "not granted", 12));
            r.addView(t, Ui.weight(1f));
            Button b = Ui.flat(a, p.getGranted() ? "Revoke" : "Grant");
            b.setFilterTouchesWhenObscured(true);
            b.setGravity(Gravity.CENTER);
            b.setOnClickListener(v -> Apps.permission(a, pkg, p.getName(), !p.getGranted(), () -> openDetail(pkg)));
            r.addView(b, Ui.wrap());
            c.addView(r);
        }
    }
}
