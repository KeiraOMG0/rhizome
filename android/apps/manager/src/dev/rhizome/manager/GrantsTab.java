package dev.rhizome.manager;

import android.view.Gravity;
import android.view.View;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.List;

import dev.rhizome.client.Capabilities;
import dev.rhizome.proto.Protocol.CapabilityInfo;
import dev.rhizome.proto.Protocol.CapabilityList;
import dev.rhizome.proto.Protocol.Grant;
import dev.rhizome.proto.Protocol.GrantList;
import dev.rhizome.proto.Protocol.PendingRequest;

/**
 * Like {@code rhizome grants / grant / revoke}: apps waiting for approval (Allow with a choice of
 * the requested capabilities, grants.decide; Deny), stored decisions (Change = grants.set with
 * other capabilities; Revoke / Forget = grants.revoke) and "Grant an app" (grants.set for an
 * installed app that has not asked yet). Capabilities an app may never hold (grants.manage,
 * shizuku, rescue, terminal, ...) are not offered; dangerous ones are marked and confirmed.
 */
final class GrantsTab extends MainActivity.Tab {
    private LinearLayout content;
    private TextView status;
    /** Capabilities this device detects (capabilities.describe), for the grant dialogs. */
    private final List<CapabilityInfo> detected = new ArrayList<>();

    GrantsTab(MainActivity a) {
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
            GrantList l = Daemon.list(c);
            try {
                CapabilityList caps = Daemon.describe(c);
                if (caps != null) {
                    Daemon.post(() -> {
                        detected.clear();
                        detected.addAll(caps.getCapabilitiesList());
                    });
                }
            } catch (dev.rhizome.client.DaemonClient.DaemonException ignored) {
                // the dialogs fall back to the capabilities the request named
            }
            return l;
        }, (h, l) -> {
            status.setVisibility(View.GONE);
            render(l);
        }, e -> {
            showError(e);
            render(GrantList.getDefaultInstance());
        });
    }

    private void showError(Exception e) {
        status.setVisibility(View.VISIBLE);
        status.setText(Daemon.explain(e));
        status.setTextColor(Ui.RED);
        status.setAlpha(1f);
    }

    private void render(GrantList l) {
        while (content.getChildCount() > 1) content.removeViewAt(1); // keep the status line

        if (l.getPendingCount() > 0) {
            content.addView(Ui.header(a, "Waiting for approval"));
            for (PendingRequest r : l.getPendingList()) content.addView(pendingRow(r));
        }
        content.addView(Ui.header(a, "Apps"));
        if (l.getGrantsCount() == 0) {
            content.addView(Ui.muted(a, "No app has asked yet. Apps appear here after you answer their request, or when you grant one below.", 14));
        }
        for (Grant g : l.getGrantsList()) content.addView(grantRow(g));
        LinearLayout buttons = Ui.horizontal(a);
        Button grant = Ui.secureButton(a, "Grant an app…");
        grant.setOnClickListener(v -> grantNew());
        buttons.addView(grant, Ui.wrap());
        Button refresh = Ui.button(a, "Refresh");
        refresh.setOnClickListener(v -> refresh());
        buttons.addView(refresh, Ui.wrap());
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP);
        lp.topMargin = dp(16);
        content.addView(buttons, lp);
        content.addView(Ui.muted(a, "Grant an app gives an installed app access before it asks (rhizome grant). "
                + "Allow lets you narrow what an app asked for.", 12));
    }

    private View pendingRow(PendingRequest r) {
        LinearLayout row = appRow(r.getPackage(), "wants: " + String.join(", ", r.getRequestedCapabilitiesList()));
        Button allow = Ui.secureButton(a, "Allow");
        Button deny = Ui.secureButton(a, "Deny");
        allow.setOnClickListener(v -> allow(r));
        deny.setOnClickListener(v -> act(c -> Daemon.decide(c, r.getId(), false, true)));
        LinearLayout col = Ui.vertical(a);
        col.addView(allow);
        col.addView(deny);
        row.addView(col);
        return row;
    }

    /** Allow a waiting request with all or some of what it asked for (grants.decide). */
    private void allow(PendingRequest r) {
        List<String> asked = new ArrayList<>(r.getRequestedCapabilitiesList());
        LinearLayout box = Ui.vertical(a);
        List<CheckBox> boxes = capabilityBoxes(box, asked, asked);
        CheckBox remember = Ui.check(a, "Remember my choice", true);
        box.addView(remember);
        Ui.confirm(a, "Allow " + Daemon.label(a, r.getPackage()) + "?", r.getPackage() + " asks for these capabilities. "
                        + "Untick the ones it should not get.", scroll(box), "Allow", anyDangerous(asked), () -> {
                    List<String> caps = ticked(boxes);
                    if (caps.isEmpty()) {
                        Ui.toast(a, "Nothing ticked: use Deny instead");
                        return;
                    }
                    // all = empty list (the daemon's "everything requested"), else the subset
                    List<String> send = caps.size() == asked.size() ? new ArrayList<>() : caps;
                    boolean keep = remember.isChecked();
                    act(c -> Daemon.decide(c, r.getId(), true, keep, send));
                });
    }

    /** grants.set for an app that has not asked: package + capabilities. */
    private void grantNew() {
        LinearLayout box = Ui.vertical(a);
        android.widget.EditText pkg = Ui.input(a, "Package, e.g. com.example.app");
        pkg.setInputType(android.text.InputType.TYPE_CLASS_TEXT | android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        box.addView(pkg);
        List<String> offered = grantableNames();
        List<String> defaults = new ArrayList<>();
        for (String c : offered) if (!Capabilities.isDangerous(c)) defaults.add(c);
        List<CheckBox> boxes = capabilityBoxes(box, offered, defaults);
        Ui.confirm(a, "Grant an app", "The app keeps this access until you revoke it. Dangerous capabilities (⚠) let it change "
                + "the device.", scroll(box), "Grant", false, () -> {
            String p = pkg.getText().toString().trim();
            if (!dev.rhizome.manager.support.Requests.isPackageName(p)) {
                Ui.toast(a, "“" + p + "” is not a package name");
                return;
            }
            setGrant(p, ticked(boxes));
        });
    }

    /** grants.set for a stored decision: the same app with other capabilities (or allow a remembered deny). */
    private void change(Grant g) {
        LinearLayout box = Ui.vertical(a);
        List<String> offered = grantableNames();
        for (String c : g.getCapabilitiesList()) if (!offered.contains(c)) offered.add(c);
        List<CheckBox> boxes = capabilityBoxes(box, offered, g.getDenied() ? new ArrayList<>() : g.getCapabilitiesList());
        Ui.confirm(a, "Access of " + Daemon.label(a, g.getPackage()), g.getPackage() + (g.getDenied() ? " is denied (remembered). "
                + "Saving allows it with the ticked capabilities." : ": tick what it may use."), scroll(box), "Save", false,
                () -> setGrant(g.getPackage(), ticked(boxes)));
    }

    /** Stores the grant; asks once more when it includes dangerous capabilities. */
    private void setGrant(String pkg, List<String> caps) {
        if (caps.isEmpty()) {
            Ui.toast(a, "Tick at least one capability (or use Revoke)");
            return;
        }
        Runnable go = () -> act(c -> Daemon.grantSet(c, pkg, caps));
        if (!anyDangerous(caps)) {
            go.run();
            return;
        }
        List<String> d = new ArrayList<>();
        for (String c : caps) if (Daemon.dangerous(c)) d.add(c);
        Ui.confirm(a, "Grant dangerous capabilities?", pkg + " will be able to: " + String.join(", ", d)
                + ". Only do this for apps you trust.", "Grant", true, go);
    }

    /** Detected capabilities an app may hold (capability.rs is_app_grantable), in daemon order. */
    private List<String> grantableNames() {
        List<String> l = new ArrayList<>();
        for (CapabilityInfo c : detected) {
            if (c.getDetected() && dev.rhizome.manager.support.Requests.appGrantable(c.getName())) l.add(c.getName());
        }
        if (l.isEmpty()) { // daemon too old for capabilities.describe: the non-dangerous defaults
            for (String c : Daemon.CAPS) if (dev.rhizome.manager.support.Requests.appGrantable(c)) l.add(c);
        }
        return l;
    }

    private List<CheckBox> capabilityBoxes(LinearLayout box, List<String> names, List<String> ticked) {
        List<CheckBox> l = new ArrayList<>();
        for (String c : names) {
            String desc = Capabilities.describe(c);
            CheckBox cb = Ui.check(a, c + (Daemon.dangerous(c) ? "  ⚠" : "") + (desc.equals(c) ? "" : "\n" + desc), ticked.contains(c));
            cb.setTag(c);
            if (Daemon.dangerous(c)) cb.setTextColor(Ui.AMBER);
            box.addView(cb);
            l.add(cb);
        }
        return l;
    }

    private android.widget.ScrollView scroll(View v) {
        android.widget.ScrollView s = new android.widget.ScrollView(a);
        s.addView(v);
        return s;
    }

    private static List<String> ticked(List<CheckBox> boxes) {
        List<String> l = new ArrayList<>();
        for (CheckBox cb : boxes) if (cb.isChecked()) l.add((String) cb.getTag());
        return l;
    }

    private static boolean anyDangerous(List<String> caps) {
        for (String c : caps) if (Daemon.dangerous(c)) return true;
        return false;
    }

    private View grantRow(Grant g) {
        String what = g.getDenied() ? "Denied (remembered)" : "Allowed: " + String.join(", ", g.getCapabilitiesList());
        for (String c : g.getCapabilitiesList()) {
            if (Capabilities.isDangerous(c)) {
                what += "  ⚠";
                break;
            }
        }
        LinearLayout row = appRow(g.getPackage(), what);
        LinearLayout col = Ui.vertical(a);
        Button change = Ui.secureButton(a, g.getDenied() ? "Allow…" : "Change");
        change.setOnClickListener(v -> change(g));
        col.addView(change);
        Button revoke = Ui.secureButton(a, g.getDenied() ? "Forget" : "Revoke");
        revoke.setOnClickListener(v -> act(c -> Daemon.revoke(c, g.getPackage())));
        col.addView(revoke);
        row.addView(col);
        return row;
    }

    private void act(Daemon.Call<GrantList> op) {
        call(op, (h, l) -> {
            status.setVisibility(View.GONE);
            render(l);
        }, this::showError);
    }

    private LinearLayout appRow(String pkg, String detail) {
        LinearLayout row = new LinearLayout(a);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPadding(0, dp(8), 0, dp(8));
        ImageView icon = new ImageView(a);
        icon.setImageDrawable(Daemon.icon(a, pkg));
        row.addView(icon, new LinearLayout.LayoutParams(dp(40), dp(40)));
        LinearLayout texts = Ui.vertical(a);
        texts.setPadding(dp(12), 0, dp(8), 0);
        texts.addView(Ui.bold(a, Daemon.label(a, pkg).toString(), 16));
        texts.addView(Ui.muted(a, pkg, 12));
        texts.addView(Ui.text(a, detail, 13));
        row.addView(texts, Ui.weight(1f));
        return row;
    }
}
