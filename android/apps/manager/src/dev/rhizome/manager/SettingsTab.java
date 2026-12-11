package dev.rhizome.manager;

import android.text.InputType;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Switch;
import android.widget.TextView;

import dev.rhizome.client.DaemonClient;
import dev.rhizome.proto.Protocol.DaemonRestartRequest;
import dev.rhizome.proto.Protocol.HelloResponse;
import dev.rhizome.proto.Protocol.Request;
import dev.rhizome.proto.Protocol.Response;
import dev.rhizome.proto.Protocol.SettingEntry;
import dev.rhizome.proto.Protocol.SettingsGetRequest;
import dev.rhizome.proto.Protocol.SettingsList;
import dev.rhizome.proto.Protocol.SettingsReloadRequest;
import dev.rhizome.proto.Protocol.SettingsSetRequest;

/**
 * More › Settings (docs/SETTINGS.md): the daemon settings that used to be config-only
 * ({@code rhizome settings}), and the manager's own update check (docs/UPDATES.md).
 *
 * The daemon decides who may change what. Standard settings need grants.manage (the manager
 * has it). Turning on a dangerous one (the terminal) also needs settings.advanced, which the
 * manager only gets through advanced mode, ticked by name; the app asks for the device
 * credential first, like advanced mode itself. Turning a dangerous setting off never needs it.
 * manager.allow_self_advanced can only be turned off here, and files.allow_protected,
 * daemon.enabled and daemon.autostart only from the PC. A v0.13+ daemon applies a change when it
 * is saved (SettingsList.live_apply; daemon.enabled / daemon.autostart are read when it starts);
 * a v0.12 daemon only when it restarts, so this screen then offers "Restart daemon now".
 */
final class SettingsTab extends MainActivity.Tab {
    private static final String CONFIRM_WORD = "ENABLE";
    private LinearLayout content;
    /** The daemon applies changes when saved (v0.13+); false for a v0.12 daemon. */
    private boolean live;

    SettingsTab(MainActivity a) {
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
        call(SettingsTab::get, this::render, e -> render(null, e));
    }

    // ---- daemon calls

    /** settings.get, or null when the daemon is too old to have it. */
    static SettingsList get(DaemonClient c) throws Exception {
        try {
            return expect(c.call("settings.get", Request.newBuilder().setSettingsGet(SettingsGetRequest.getDefaultInstance())), "settings.get");
        } catch (DaemonClient.DaemonException e) {
            if (Daemon.unsupported(e)) return null;
            throw e;
        }
    }

    /** settings.reload (v0.13+), or null when the daemon is too old to have it. */
    static SettingsList reload(DaemonClient c) throws Exception {
        try {
            return expect(c.call("settings.reload", Request.newBuilder().setSettingsReload(SettingsReloadRequest.getDefaultInstance())), "settings.reload");
        } catch (DaemonClient.DaemonException e) {
            if (Daemon.unsupported(e)) return null;
            throw e;
        }
    }

    static SettingsList set(DaemonClient c, String key, String value) throws Exception {
        return expect(c.call("settings.set", Request.newBuilder().setSettingsSet(SettingsSetRequest.newBuilder().setKey(key).setValue(value))), "settings.set");
    }

    private static SettingsList expect(Response r, String op) throws DaemonClient.DaemonException {
        if (r.getResultCase() != Response.ResultCase.SETTINGS) {
            throw new DaemonClient.DaemonException("TRANSPORT", op, "unexpected answer from the daemon (" + r.getResultCase() + ")");
        }
        return r.getSettings();
    }

    // ---- UI

    private void render(HelloResponse h, Object result) {
        content.removeAllViews();
        content.addView(Ui.header(a, "Settings"));
        LinearLayout daemon = Ui.card(a, "Daemon");
        if (result instanceof Exception) {
            daemon.addView(Ui.colored(a, Daemon.explain((Exception) result), 14, Ui.RED));
        } else if (result == null) {
            daemon.addView(Ui.colored(a, "The installed Rhizome module cannot change settings from the app yet. Update the module, "
                    + "or edit /data/adb/rhizome/config as root.", 14, Ui.AMBER));
        } else {
            renderDaemon(daemon, (SettingsList) result);
        }
        content.addView(daemon);
        content.addView(updatesCard(h));
        Button refresh = Ui.flat(a, "Refresh");
        refresh.setOnClickListener(v -> refresh());
        content.addView(refresh, Ui.wrap());
    }

    private void renderDaemon(LinearLayout card, SettingsList l) {
        live = l.getLiveApply();
        String where = "Stored in " + (l.getConfigPath().isEmpty() ? "(no config file)" : l.getConfigPath()) + ". ";
        if (live) {
            card.addView(Ui.muted(a, where + "A change applies as soon as it is saved"
                    + (l.getWatching() ? "; edits of the file by hand apply by themselves." : "."), 13));
        } else {
            card.addView(Ui.muted(a, where + "A change applies when the daemon restarts.", 13));
        }
        if (live && l.getReloadPending()) {
            card.addView(Ui.colored(a, "The file has edits the daemon has not applied yet.", 13, Ui.AMBER));
            Button apply = Ui.button(a, "Apply the file now");
            apply.setOnClickListener(v -> reloadFile());
            card.addView(apply, Ui.wrap());
        }
        if (!live && l.getRestartRequired()) {
            card.addView(Ui.colored(a, "Some settings differ from what the running daemon uses: restart the daemon to apply them.", 13, Ui.AMBER));
            Button restart = Ui.button(a, "Restart daemon now");
            restart.setOnClickListener(v -> Ui.confirm(a, "Restart the daemon?",
                    "It reads its config again and comes back in a few seconds. Open terminals and other sessions end, "
                            + "and Shizuku apps reconnect.", "Restart", false, this::restartDaemon));
            card.addView(restart, Ui.wrap());
        }
        for (String p : l.getProblemsList()) card.addView(Ui.colored(a, "Config problem: " + p, 12, Ui.AMBER));
        for (SettingEntry e : l.getSettingsList()) {
            card.addView(Ui.divider(a));
            card.addView(row(e));
        }
    }

    private View row(SettingEntry e) {
        LinearLayout box = Ui.vertical(a);
        box.setPadding(0, dp(8), 0, dp(8));
        boolean dangerous = e.getClass_().equals("dangerous") || e.getClass_().equals("host_only");
        String title = e.getKey() + (dangerous ? "  ⚠" : "");
        if ("bool".equals(e.getKind())) {
            Switch sw = new Switch(a);
            sw.setText(title);
            sw.setChecked("true".equals(e.getValue()));
            sw.setEnabled(e.getSettable());
            sw.setFilterTouchesWhenObscured(true);
            sw.setOnClickListener(v -> {
                boolean on = sw.isChecked();
                sw.setChecked(!on); // keep showing the stored value until the daemon confirms the change
                change(e, on ? "true" : "false");
            });
            box.addView(sw);
        } else {
            LinearLayout line = Ui.horizontal(a);
            line.addView(Ui.bold(a, title, 15), Ui.weight(1f));
            Button edit = Ui.flat(a, e.getValue());
            edit.setEnabled(e.getSettable());
            edit.setOnClickListener(v -> edit(e));
            line.addView(edit, Ui.wrap());
            box.addView(line);
        }
        box.addView(Ui.muted(a, e.getDescription(), 12));
        if (!e.getValue().equals(e.getRunning())) {
            String why;
            if (!live) why = "Running daemon uses " + e.getRunning() + " until it restarts";
            else if ("next_start".equals(e.getApplies())) why = "Read when the daemon starts; the running daemon is not affected";
            else why = "Not applied yet: the running daemon uses " + e.getRunning();
            box.addView(Ui.colored(a, why, 12, Ui.AMBER));
        }
        if (!e.getNote().isEmpty()) box.addView(Ui.muted(a, e.getNote(), 12));
        return box;
    }

    private void edit(SettingEntry e) {
        if ("enum".equals(e.getKind())) {
            String[] items = e.getAllowed().split(",");
            int sel = 0;
            for (int i = 0; i < items.length; i++) if (items[i].equals(e.getValue())) sel = i;
            int[] picked = {sel};
            View sp = Ui.spinner(a, items, sel, i -> picked[0] = i);
            Ui.confirm(a, e.getKey(), e.getDescription(), sp, "Save", false, () -> change(e, items[picked[0]]));
            return;
        }
        Ui.prompt(a, e.getKey(), e.getDescription() + "\nAllowed: " + e.getAllowed(), e.getValue(), InputType.TYPE_CLASS_NUMBER, v -> change(e, v.trim()));
    }

    /** Confirms as the setting's class demands, then sends settings.set. */
    private void change(SettingEntry e, String value) {
        if (value.equals(e.getValue())) return;
        boolean turningOnDangerous = e.getClass_().equals("dangerous") && "true".equals(value);
        if (turningOnDangerous) {
            Ui.confirm(a, "Turn on " + e.getKey() + "?", e.getDescription()
                            + "\n\nThis is a dangerous setting. The daemon only accepts it while advanced mode lists settings.advanced; "
                            + "you will confirm with your screen lock. " + (live ? "It applies at once." : "It applies when the daemon restarts."),
                    "Continue", true, () -> confirmUser(() -> send(e.getKey(), value, true)));
            return;
        }
        if (e.getClass_().equals("restrict_only")) {
            Ui.confirm(a, "Change " + e.getKey() + "?", e.getDescription()
                            + "\n\nThe app can only make this more restrictive: turning it back needs the PC (rhizome settings set "
                            + e.getKey() + " " + e.getValue() + ") or root.",
                    "Change", true, () -> send(e.getKey(), value, false));
            return;
        }
        send(e.getKey(), value, false);
    }

    private void send(String key, String value, boolean advanced) {
        String cli = "rhizome settings set " + key + " " + value + (advanced ? " --confirm" : "");
        a.job(advanced ? Daemon.caps("settings.advanced") : Daemon.CAPS, Daemon.TIMEOUT_MS, c -> {
            if (advanced) Daemon.need(c, "settings.advanced", "settings.set", cli);
            return set(c, key, value);
        }, (h, l) -> {
            if (!l.getLiveApply()) Ui.toast(a, "Saved: applies when the daemon restarts");
            else if (l.getAppliedCount() == 0) Ui.toast(a, "Saved");
            else Ui.toast(a, "Applied");
            render(h, l);
            // Side effects worth seeing (e.g. open terminal sessions closed).
            if (l.getAppliedCount() > 1) Ui.info(a, "Applied", String.join("\n", l.getAppliedList()));
        }, ex -> Ui.error(a, "Not changed", ex));
    }

    /** settings.reload: apply hand edits of the config file now (the daemon's watcher normally does). */
    private void reloadFile() {
        a.job(Daemon.CAPS, Daemon.TIMEOUT_MS, SettingsTab::reload, (h, l) -> {
            if (l == null) {
                Ui.info(a, "Restart to apply", "The installed Rhizome module is older than v0.13 and reads its config only when the daemon starts.");
                return;
            }
            render(h, l);
            StringBuilder msg = new StringBuilder(l.getAppliedCount() == 0 ? "Nothing to apply." : String.join("\n", l.getAppliedList()));
            for (String p : l.getProblemsList()) msg.append("\n\nNot applied: ").append(p);
            Ui.info(a, "Config file applied", msg.toString());
        }, ex -> Ui.error(a, "Not applied", ex));
    }

    /** daemon.restart (module v0.12+), then reload this screen from the new daemon. */
    private void restartDaemon() {
        a.job(Daemon.CAPS, Daemon.TIMEOUT_MS, c -> {
            try {
                Response r = c.call("daemon.restart", Request.newBuilder().setDaemonRestart(DaemonRestartRequest.getDefaultInstance()));
                return r.getDaemonRestart().getDelayMs();
            } catch (DaemonClient.DaemonException e) {
                if (Daemon.unsupported(e)) return -1;
                throw e;
            }
        }, (h, delay) -> {
            if (delay < 0) {
                Ui.info(a, "Reboot to apply", "The installed Rhizome module is older than v0.12 and cannot restart its daemon. "
                        + "Reboot the phone to apply the settings, or update the module.");
                return;
            }
            Ui.toast(a, "Restarting the daemon…");
            content.removeAllViews();
            content.addView(Ui.muted(a, "Restarting the daemon…", 14));
            // The old daemon exits after `delay`; the module's supervisor starts the new one 1 s later.
            content.postDelayed(this::refresh, delay + 2500);
        }, ex -> Ui.error(a, "Not restarted", ex));
    }

    /** Device credential, or a typed word when the phone has no secure lock screen. */
    private void confirmUser(Runnable ok) {
        if (a.confirmCredential("Change a Rhizome setting", "Confirm it is you", ok)) return;
        Ui.prompt(a, "Type " + CONFIRM_WORD, "This phone has no secure lock screen, so type " + CONFIRM_WORD + " to confirm.", "", 0, typed -> {
            if (typed.equals(CONFIRM_WORD)) ok.run();
            else Ui.toast(a, "Not confirmed: nothing changed");
        });
    }

    private LinearLayout updatesCard(HelloResponse h) {
        LinearLayout card = Ui.card(a, "Updates");
        card.addView(Ui.muted(a, "Ask GitHub (api.github.com) for the latest Rhizome release. Only the manager connects, only "
                + "when you check (or daily, if you turn on automatic checks); the daemon never uses the network. Nothing is "
                + "downloaded or installed.", 13));
        card.addView(Ui.muted(a, "Manager " + Daemon.VERSION + (h != null ? " · daemon " + h.getDaemonVersion() : ""), 13));
        Switch auto = new Switch(a);
        auto.setText("Check automatically (once a day)");
        auto.setChecked(Updates.auto(a));
        auto.setOnCheckedChangeListener((b, on) -> Updates.setAuto(a, on));
        card.addView(auto);
        long last = Updates.lastCheck(a);
        TextView lastView = Ui.muted(a, last > 0 ? "Last checked " + Ui.time(last) : "Never checked", 12);
        card.addView(lastView);
        Button check = Ui.button(a, "Check for updates");
        check.setOnClickListener(v -> {
            check.setEnabled(false);
            Updates.check(a, r -> {
                check.setEnabled(true);
                lastView.setText("Last checked " + Ui.time(System.currentTimeMillis()));
                if (!Ui.gone(a)) Updates.show(a, r);
            }, ex -> {
                check.setEnabled(true);
                if (Ui.gone(a)) return;
                // A blocked network (ROM per-app switch): offer to allow it, then check again.
                NetAccess.handle(a, ex, check::performClick,
                        () -> Ui.info(a, "Update check failed", ex.getMessage() == null ? ex.toString() : ex.getMessage()));
            });
        });
        card.addView(check, Ui.wrap());
        return card;
    }
}
