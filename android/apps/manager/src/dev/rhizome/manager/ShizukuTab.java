package dev.rhizome.manager;

import android.view.Gravity;
import android.view.View;
import android.widget.Button;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import dev.rhizome.proto.Protocol.ShizukuApp;
import dev.rhizome.proto.Protocol.ShizukuAppList;
import dev.rhizome.proto.Protocol.ShizukuCoexistence;
import dev.rhizome.proto.Protocol.ShizukuServerInfo;
import dev.rhizome.proto.Protocol.ShizukuStatus;

/**
 * More > Shizuku: Rhizome's Shizuku-compatible servers (docs/SHIZUKU.md). Turn the feature on or
 * off, see both servers, and decide per app whether it gets shell (adb-level) or root access.
 */
final class ShizukuTab extends MainActivity.Tab {
    private LinearLayout content;
    private TextView status;
    private ShizukuStatus last = ShizukuStatus.getDefaultInstance();

    ShizukuTab(MainActivity a) {
        super(a);
    }

    @Override
    View build() {
        ScrollView scroll = new ScrollView(a);
        content = Ui.page(a);
        status = Ui.muted(a, "Loading…", 14);
        content.addView(status);
        scroll.addView(content);
        return scroll;
    }

    @Override
    void refresh() {
        call(c -> {
            ShizukuStatus s = Shizuku.status(c);
            return new Object[]{s, Shizuku.apps(c)};
        }, (h, r) -> {
            status.setVisibility(View.GONE);
            render((ShizukuStatus) r[0], (ShizukuAppList) r[1]);
        }, e -> {
            showError(e);
            render(ShizukuStatus.getDefaultInstance(), ShizukuAppList.getDefaultInstance());
        });
    }

    private void showError(Exception e) {
        status.setVisibility(View.VISIBLE);
        status.setText(Daemon.explain(e));
        status.setTextColor(Ui.RED);
        status.setAlpha(1f);
    }

    private void render(ShizukuStatus s, ShizukuAppList l) {
        last = s;
        while (content.getChildCount() > 1) content.removeViewAt(1); // keep the status line
        content.addView(Ui.header(a, "Shizuku"));
        content.addView(Ui.muted(a, "Apps built on the Shizuku API can use shell (adb-level) or root access through Rhizome, "
                + "after you approve each one. The Shizuku app is not needed. Apps that require the Shizuku app itself will not work.", 13));

        LinearLayout card = Ui.card(a, "Servers");
        if (!s.getAvailable()) {
            Ui.row(card, "Available", s.getReason().isEmpty() ? "no" : "no: " + s.getReason());
        } else {
            Ui.row(card, "Enabled", s.getEnabled() ? "yes" : "no");
            for (ShizukuServerInfo i : s.getServersList()) {
                String v = i.getState() + (i.getState().equals("running") ? " · uid " + i.getUid() + " · " + i.getSelinuxContext() + " · " + i.getClients() + " app(s)" : "");
                if (!i.getProblem().isEmpty()) v += "\n" + i.getProblem();
                Ui.row(card, i.getLevel(), v);
            }
            if (s.getEnabled()) Ui.row(card, "New apps ask", s.getDefaultLevel() + " server");
        }
        content.addView(card);
        if (s.getAvailable()) {
            Button toggle = s.getEnabled() ? Ui.secureButton(a, "Turn off") : Ui.secureButton(a, "Turn on");
            toggle.setOnClickListener(v -> {
                if (s.getEnabled()) {
                    Ui.confirm(a, "Turn off Shizuku?", "Both servers stop; apps lose their access until it is turned on again.", "Turn off", false,
                            () -> actStatus(false));
                } else {
                    Ui.confirm(a, "Turn on Shizuku?", "Rhizome starts its Shizuku servers. Apps still need your approval, one by one, before they get any access.", "Turn on", true,
                            () -> actStatus(true));
                }
            });
            content.addView(toggle, Ui.wrap());
            renderCoexistence(s.getCoexistence());
        }

        content.addView(Ui.header(a, "Apps"));
        if (!l.getNote().isEmpty()) content.addView(Ui.colored(a, l.getNote(), 13, Ui.AMBER));
        if (l.getAppsCount() == 0) content.addView(Ui.muted(a, "No Shizuku app found (apps appear once installed, or after they ask).", 14));
        for (ShizukuApp app : l.getAppsList()) content.addView(appRow(app));
        Button refresh = Ui.button(a, "Refresh");
        refresh.setOnClickListener(v -> refresh());
        LinearLayout.LayoutParams lp = Ui.wrap();
        lp.topMargin = dp(16);
        content.addView(refresh, lp);
    }

    /** The real Shizuku app / Sui on this device, and whether Rhizome steps aside for them. */
    private void renderCoexistence(ShizukuCoexistence c) {
        LinearLayout card = Ui.card(a, "Shizuku app and Sui");
        Ui.row(card, "Found", Shizuku.describeOthers(c));
        boolean always = c.getMode().equals("always");
        Ui.row(card, "Rhizome", always ? "serves every Shizuku app, even while they run" : c.getYielding() ? "stepping aside (serves only the apps you chose)" : "serves Shizuku apps (steps aside when they run)");
        if (!c.getNote().isEmpty()) card.addView(Ui.muted(a, c.getNote(), 12));
        content.addView(card);
        if (!Shizuku.othersPresent(c) && !always) return;
        Button mode = Ui.secureButton(a, always ? "Step aside for them" : "Serve all apps anyway");
        mode.setOnClickListener(v -> {
            if (always) {
                actCoexist("auto", null, false);
            } else {
                Ui.confirm(a, "Serve every Shizuku app?", "While the Shizuku app or Sui runs, both servers will offer themselves to each app and the first one to reach it wins. "
                        + "Apps may then ask for permission in the wrong place. Choosing single apps is safer.", "Serve all", false, () -> actCoexist("always", null, false));
            }
        });
        content.addView(mode, Ui.wrap());
    }

    private void actCoexist(String mode, String pkg, boolean on) {
        call(c -> Shizuku.coexist(c, mode, pkg, on), (h, s) -> refresh(), e -> Ui.error(a, "Shizuku", e));
    }

    private View appRow(ShizukuApp app) {
        String pkg = app.getPackage();
        LinearLayout row = Ui.vertical(a);
        row.setPadding(0, dp(8), 0, dp(8));
        LinearLayout head = new LinearLayout(a);
        head.setGravity(Gravity.CENTER_VERTICAL);
        ImageView icon = new ImageView(a);
        icon.setImageDrawable(Daemon.icon(a, pkg));
        head.addView(icon, new LinearLayout.LayoutParams(dp(40), dp(40)));
        LinearLayout texts = Ui.vertical(a);
        texts.setPadding(dp(12), 0, dp(8), 0);
        texts.addView(Ui.bold(a, Daemon.label(a, pkg).toString(), 16));
        texts.addView(Ui.muted(a, pkg + (app.getAttachedCount() > 0 ? " · running on " + String.join(", ", app.getAttachedList()) : ""), 12));
        TextView st = Ui.text(a, Shizuku.describe(app), 13);
        if (app.getState().equals("allowed") && app.getLevel().equals("root")) st.setTextColor(Ui.RED);
        texts.addView(st);
        if (app.getRhizomeServes()) texts.addView(Ui.muted(a, "Rhizome serves it even while the Shizuku app / Sui runs", 12));
        head.addView(texts, Ui.weight(1f));
        row.addView(head);

        LinearLayout buttons = new LinearLayout(a);
        buttons.setGravity(Gravity.END);
        switch (app.getState()) {
            case "allowed":
                if (app.getLevel().equals("root") && Shizuku.shellUsable(last)) buttons.addView(button("Shell only", () -> allow(pkg, "shell")));
                if (app.getLevel().equals("shell")) buttons.addView(button("Root", () -> allow(pkg, "root")));
                buttons.addView(button("Revoke", () -> Ui.confirm(a, "Revoke " + Daemon.label(a, pkg) + "?", "The app loses Shizuku access and is stopped if it is running. It can ask again.", "Revoke", false,
                        () -> act(c -> Shizuku.set(c, "revoke", pkg, "")))));
                break;
            case "denied":
            case "signer_changed":
                buttons.addView(button("Forget", () -> act(c -> Shizuku.set(c, "revoke", pkg, ""))));
                break;
            case "pending":
                buttons.addView(button("Deny", () -> act(c -> Shizuku.decide(c, app.getPendingId(), false, "", true))));
                if (Shizuku.shellUsable(last)) buttons.addView(button("Allow shell", () -> act(c -> Shizuku.decide(c, app.getPendingId(), true, "shell", true))));
                buttons.addView(button("Allow root", () -> confirmRoot(pkg, () -> act(c -> Shizuku.decide(c, app.getPendingId(), true, "root", true)))));
                break;
            default:
                buttons.addView(button("Deny", () -> act(c -> Shizuku.set(c, "deny", pkg, ""))));
                if (Shizuku.shellUsable(last)) buttons.addView(button("Allow shell", () -> allow(pkg, "shell")));
                buttons.addView(button("Allow root", () -> allow(pkg, "root")));
        }
        if (Shizuku.othersPresent(last.getCoexistence())) {
            boolean prefer = app.getRhizomeServes();
            buttons.addView(button(prefer ? "Leave to Shizuku" : "Use Rhizome", () -> actCoexist(null, pkg, !prefer)));
        }
        row.addView(buttons);
        row.addView(Ui.divider(a));
        return row;
    }

    private Button button(String label, Runnable r) {
        Button b = Ui.secureButton(a, label);
        b.setOnClickListener(v -> r.run());
        return b;
    }

    private void confirmRoot(String pkg, Runnable ok) {
        Ui.confirm(a, "Give " + Daemon.label(a, pkg) + " root?", pkg + " will be able to run anything as root (uid 0), through the Shizuku API. "
                + "Only allow apps you trust completely.", "Allow root", true, ok);
    }

    private void allow(String pkg, String level) {
        Runnable go = () -> act(c -> Shizuku.set(c, "allow", pkg, level));
        if (level.equals("root")) confirmRoot(pkg, go);
        else go.run();
    }

    private void act(Daemon.Call<ShizukuAppList> op) {
        call(op, (h, l) -> refresh(), e -> Ui.error(a, "Shizuku", e));
    }

    private void actStatus(boolean on) {
        call(c -> Shizuku.setEnabled(c, on), (h, s) -> refresh(), e -> Ui.error(a, "Shizuku", e));
    }
}
