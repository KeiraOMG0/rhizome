package dev.rhizome.manager;

import android.view.Gravity;
import android.view.View;
import android.widget.Button;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import dev.rhizome.client.Capabilities;
import dev.rhizome.proto.Protocol.Grant;
import dev.rhizome.proto.Protocol.GrantList;
import dev.rhizome.proto.Protocol.PendingRequest;

/** Apps waiting for approval (Allow / Deny) and stored decisions (Revoke / Forget). */
final class GrantsTab extends MainActivity.Tab {
    private LinearLayout content;
    private TextView status;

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
        call(Daemon::list, (h, l) -> {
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
            content.addView(Ui.muted(a, "No app has asked yet. Apps appear here after you answer their request.", 14));
        }
        for (Grant g : l.getGrantsList()) content.addView(grantRow(g));
        Button refresh = Ui.button(a, "Refresh");
        refresh.setOnClickListener(v -> refresh());
        LinearLayout.LayoutParams lp = Ui.wrap();
        lp.topMargin = dp(16);
        content.addView(refresh, lp);
    }

    private View pendingRow(PendingRequest r) {
        LinearLayout row = appRow(r.getPackage(), "wants: " + String.join(", ", r.getRequestedCapabilitiesList()));
        Button allow = Ui.secureButton(a, "Allow");
        Button deny = Ui.secureButton(a, "Deny");
        allow.setOnClickListener(v -> act(c -> Daemon.decide(c, r.getId(), true, true)));
        deny.setOnClickListener(v -> act(c -> Daemon.decide(c, r.getId(), false, true)));
        row.addView(deny);
        row.addView(allow);
        return row;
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
        Button revoke = Ui.secureButton(a, g.getDenied() ? "Forget" : "Revoke");
        revoke.setOnClickListener(v -> act(c -> Daemon.revoke(c, g.getPackage())));
        row.addView(revoke);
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
