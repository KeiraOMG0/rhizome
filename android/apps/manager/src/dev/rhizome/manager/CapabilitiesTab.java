package dev.rhizome.manager;

import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;

import java.util.ArrayList;
import java.util.List;

import dev.rhizome.client.Capabilities;
import dev.rhizome.proto.Protocol.CapabilityInfo;
import dev.rhizome.proto.Protocol.CapabilityList;
import dev.rhizome.proto.Protocol.HelloResponse;

/**
 * Like {@code rhizome capabilities}: every capability, detected or not (and why), tier,
 * backend, dangerous, the operations that need it, and whether the manager holds it. The
 * session asks for every capability the manager's screens can use, dangerous ones included,
 * so "granted" shows exactly what the daemon lets the manager do.
 */
final class CapabilitiesTab extends MainActivity.Tab {
    private LinearLayout content;

    CapabilitiesTab(MainActivity a) {
        super(a);
    }

    @Override
    View build() {
        ScrollView scroll = new ScrollView(a);
        content = Ui.page(a);
        content.addView(Ui.muted(a, "Loading…", 14));
        scroll.addView(content);
        return scroll;
    }

    static List<String> everything() {
        List<String> all = new ArrayList<>(Daemon.CAPS);
        all.addAll(Daemon.DANGEROUS);
        // Asked for by More › Settings only (dangerous settings); listed so "granted" is true here too.
        if (!all.contains("settings.advanced")) all.add("settings.advanced");
        return all;
    }

    @Override
    void refresh() {
        call(everything(), Daemon.TIMEOUT_MS, Daemon::describe, this::render, this::renderError);
    }

    private void render(HelloResponse h, CapabilityList caps) {
        content.removeAllViews();
        content.addView(Ui.header(a, "Capabilities"));
        content.addView(Ui.muted(a, "Connected as “" + h.getPeerClass() + "”. Granted = this manager session may use it. "
                + "The daemon gives the manager its non-dangerous capabilities plus grants.manage; dangerous "
                + "capabilities (⚠) only while advanced mode is on and lists them (More › Advanced mode, "
                + "docs/SECURITY.md). Otherwise actions that need them explain why and show the CLI command.", 13));
        if (caps == null) {
            content.addView(Ui.colored(a, "The installed Rhizome module is too old to describe its capabilities. "
                    + "Showing what it detected; update the module for details.", 13, Ui.AMBER));
            for (String c : h.getCapabilitiesList()) {
                capability(CapabilityInfo.newBuilder().setName(c).setDetected(true)
                        .setGranted(h.getGrantedCapabilitiesList().contains(c))
                        .setDangerous(Capabilities.isDangerous(c)).build());
            }
        } else {
            int granted = 0;
            for (CapabilityInfo c : caps.getCapabilitiesList()) if (c.getGranted()) granted++;
            content.addView(Ui.text(a, granted + " of " + caps.getCapabilitiesCount() + " granted to the manager", 14));
            for (CapabilityInfo c : caps.getCapabilitiesList()) capability(c);
        }
        Button b = Ui.button(a, "Refresh");
        b.setOnClickListener(v -> refresh());
        content.addView(b, Ui.wrap());
    }

    private void capability(CapabilityInfo c) {
        LinearLayout box = Ui.vertical(a);
        box.setPadding(0, dp(8), 0, dp(8));
        String mark = c.getDetected() ? "✓  " : "✗  ";
        box.addView(Ui.colored(a, mark + c.getName() + (c.getDangerous() ? "  ⚠ dangerous" : ""), 15, c.getDetected() ? Ui.GREEN : Ui.RED));
        String desc = Capabilities.describe(c.getName());
        if (!desc.equals(c.getName())) box.addView(Ui.text(a, desc, 13));
        StringBuilder more = new StringBuilder();
        if (c.getDetected()) {
            if (!c.getBackend().isEmpty()) more.append("via ").append(c.getBackend()).append(" · ");
        } else {
            more.append(c.getReason().isEmpty() ? "not detected" : "not detected: " + c.getReason()).append(" · ");
        }
        more.append(c.getTier().isEmpty() ? "standard" : c.getTier()).append(" tier");
        box.addView(Ui.muted(a, more.toString(), 12));
        box.addView(c.getGranted() ? Ui.colored(a, "granted to the manager", 12, Ui.GREEN)
                : Ui.muted(a, c.getDetected() && c.getDangerous() ? "not given to the manager (dangerous: needs advanced mode)" : "not granted to the manager", 12));
        if (c.getOperationsCount() > 0) box.addView(Ui.muted(a, "operations: " + String.join(", ", c.getOperationsList()), 11));
        content.addView(Ui.divider(a));
        content.addView(box);
    }

    private void renderError(Exception e) {
        content.removeAllViews();
        content.addView(Ui.colored(a, Daemon.explain(e), 14, Ui.RED));
        Button b = Ui.button(a, "Retry");
        b.setOnClickListener(v -> refresh());
        content.addView(b, Ui.wrap());
    }
}
