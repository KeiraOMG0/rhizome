package dev.rhizome.manager;

import android.view.View;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Switch;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import dev.rhizome.client.Capabilities;
import dev.rhizome.proto.Protocol.CapabilityInfo;
import dev.rhizome.proto.Protocol.CapabilityList;
import dev.rhizome.proto.Protocol.HelloResponse;
import dev.rhizome.proto.Protocol.ManagerAdvanced;

/**
 * More › Advanced mode (like {@code rhizome manager advanced}). Off by default. While on, the
 * daemon may grant the manager the dangerous capabilities ticked here, each still asked for
 * per action, so the manager can do what the CLI does. Turning it on needs the device's
 * lock-screen credential (or, without a secure lock screen, a typed confirmation); turning it
 * off never does. The daemon config can forbid turning it on from the phone
 * ({@code manager.allow_self_advanced = false}); then only the PC or root can.
 */
final class AdvancedTab extends MainActivity.Tab {
    private static final String CONFIRM_WORD = "ENABLE";
    private LinearLayout content;

    /** State + descriptions, read in one session. */
    static final class Loaded {
        ManagerAdvanced mode;
        CapabilityList caps;
    }

    AdvancedTab(MainActivity a) {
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

    @Override
    void refresh() {
        call(c -> {
            Loaded l = new Loaded();
            l.mode = Daemon.advancedGet(c);
            if (l.mode != null) l.caps = Daemon.describe(c);
            return l;
        }, this::render, this::renderError);
    }

    private static String describe(String cap, CapabilityList caps) {
        if (cap.equals("mod.*")) return "Call the root operations of every enabled root module";
        if (cap.startsWith("mod.")) return "Call the root operations of " + cap.substring(4);
        String d = Capabilities.describe(cap);
        if (caps != null) {
            for (CapabilityInfo i : caps.getCapabilitiesList()) {
                if (i.getName().equals(cap) && !i.getDetected()) {
                    d += " (not available on this device" + (i.getReason().isEmpty() ? "" : ": " + i.getReason()) + ")";
                }
            }
        }
        return d;
    }

    /** Capabilities "all" leaves out (rhizome_core::advanced::by_name_only): never pre-ticked. */
    static boolean byNameOnly(String cap) {
        return cap.startsWith("terminal") || cap.equals("settings.advanced");
    }

    private void render(HelloResponse h, Loaded l) {
        content.removeAllViews();
        content.addView(Ui.header(a, "Advanced mode"));
        if (l.mode == null) {
            content.addView(Ui.colored(a, "The installed Rhizome module does not have advanced mode yet. Update the module.", 14, Ui.AMBER));
            return;
        }
        ManagerAdvanced m = l.mode;
        content.addView(Ui.text(a, "Normally the manager can look at everything but change nothing that is dangerous: installing "
                + "and removing apps, writing files, signalling processes, calling root modules, rescue actions, app "
                + "backups and the terminal are reserved for the computer (rhizome CLI over adb) and root.\n\nAdvanced mode lets the manager do those things too, for the "
                + "capabilities you tick. Each action still asks for its capability and still shows a confirmation. "
                + "The change is logged by the daemon and can be undone from here or from the PC "
                + "(rhizome manager advanced off).", 14));
        content.addView(Ui.colored(a, m.getEnabled() ? "Advanced mode is ON" : "Advanced mode is off", 16, m.getEnabled() ? Ui.AMBER : Ui.GREEN));
        if (m.getChangedAtMs() > 0) {
            content.addView(Ui.muted(a, "Last changed by " + (m.getChangedBy().isEmpty() ? "-" : m.getChangedBy()) + ", " + Ui.time(m.getChangedAtMs()), 12));
        }
        boolean canEnable = m.getSelfEnableAllowed();
        if (!canEnable) {
            content.addView(Ui.colored(a, "Turning it on from the phone is disabled by the daemon config "
                    + "(manager.allow_self_advanced = false). Enable it from the PC:\nrhizome manager advanced on", 13, Ui.AMBER));
            Button copy = Ui.flat(a, "Copy command");
            copy.setOnClickListener(v -> Ui.copy(a, "rhizome manager advanced on"));
            content.addView(copy, Ui.wrap());
        }

        Switch master = new Switch(a);
        master.setText("Advanced mode");
        master.setChecked(m.getEnabled());
        master.setEnabled(canEnable || m.getEnabled());
        content.addView(master);

        content.addView(Ui.bold(a, "Capabilities the manager may be given", 15));
        List<String> current = m.getEnabled() || m.getCapabilitiesCount() > 0 ? m.getCapabilitiesList() : m.getAvailableList();
        // The terminal (advanced tier) and settings.advanced are never ticked by default: like
        // "all" in the daemon (rhizome_core::advanced::default_list) they must be chosen by name.
        if (!(m.getEnabled() || m.getCapabilitiesCount() > 0)) {
            List<String> d = new ArrayList<>(current);
            d.removeIf(AdvancedTab::byNameOnly);
            current = d;
        }
        Map<String, CheckBox> boxes = new LinkedHashMap<>();
        for (String cap : m.getAvailableList()) {
            CheckBox cb = Ui.check(a, cap + "  ⚠", current.contains(cap));
            cb.setEnabled(canEnable);
            content.addView(cb);
            content.addView(Ui.muted(a, describe(cap, l.caps), 12));
            boxes.put(cap, cb);
        }
        // Module entries stored individually (mod.<package>) are shown too.
        for (String cap : m.getCapabilitiesList()) {
            if (boxes.containsKey(cap)) continue;
            CheckBox cb = Ui.check(a, cap + "  ⚠", true);
            cb.setEnabled(canEnable);
            content.addView(cb);
            content.addView(Ui.muted(a, describe(cap, l.caps), 12));
            boxes.put(cap, cb);
        }

        Button apply = Ui.button(a, "Apply");
        apply.setFilterTouchesWhenObscured(true);
        apply.setOnClickListener(v -> {
            List<String> picked = new ArrayList<>();
            for (Map.Entry<String, CheckBox> e : boxes.entrySet()) if (e.getValue().isChecked()) picked.add(e.getKey());
            if (!master.isChecked()) {
                if (!m.getEnabled()) {
                    Ui.toast(a, "Advanced mode is already off");
                    return;
                }
                Ui.confirm(a, "Turn off advanced mode?", "The manager goes back to its standard capabilities.", "Turn off", false,
                        () -> set(false, picked));
                return;
            }
            if (picked.isEmpty()) {
                Ui.toast(a, "Tick at least one capability, or switch advanced mode off");
                return;
            }
            Ui.confirm(a, "Turn on advanced mode?", "The manager app may then be granted, per action:\n\n• "
                            + String.join("\n• ", picked) + "\n\nThese run as root on this phone and can break apps or data. "
                            + (picked.stream().anyMatch(c -> c.startsWith("terminal")) ? "The terminal gives the manager a shell"
                            + (picked.contains("terminal.root") ? " (and a root shell)" : "") + " on this phone, only while the daemon config enables it. " : "")
                            + "Only turn this on if you understand the risk.", "Continue", true,
                    () -> confirmUser(() -> set(true, picked)));
        });
        content.addView(apply, Ui.wrap());
        Button refresh = Ui.flat(a, "Refresh");
        refresh.setOnClickListener(v -> refresh());
        content.addView(refresh, Ui.wrap());
    }

    /** Device credential, or a typed word when the phone has no secure lock screen. */
    private void confirmUser(Runnable ok) {
        if (a.confirmCredential("Turn on Rhizome advanced mode", "Confirm it is you", ok)) return;
        Ui.prompt(a, "Type " + CONFIRM_WORD, "This phone has no secure lock screen, so type " + CONFIRM_WORD + " to confirm.", "", 0, typed -> {
            if (typed.equals(CONFIRM_WORD)) ok.run();
            else Ui.toast(a, "Not confirmed: nothing changed");
        });
    }

    private void set(boolean enabled, List<String> caps) {
        a.job(Daemon.CAPS, Daemon.TIMEOUT_MS, c -> Daemon.advancedSet(c, enabled, caps), (h, m) -> {
            Ui.toast(a, m.getEnabled() ? "Advanced mode is on" : "Advanced mode is off");
            refresh();
        }, e -> Ui.error(a, "Not changed", e));
    }

    private void renderError(Exception e) {
        content.removeAllViews();
        content.addView(Ui.colored(a, Daemon.explain(e), 14, Ui.RED));
        Button b = Ui.button(a, "Retry");
        b.setOnClickListener(v -> refresh());
        content.addView(b, Ui.wrap());
    }
}
