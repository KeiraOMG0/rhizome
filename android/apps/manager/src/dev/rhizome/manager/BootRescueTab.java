package dev.rhizome.manager;

import android.graphics.Typeface;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

import dev.rhizome.proto.Protocol.BootEvent;
import dev.rhizome.proto.Protocol.BootGuard;
import dev.rhizome.proto.Protocol.BootLog;
import dev.rhizome.proto.Protocol.BootReason;
import dev.rhizome.proto.Protocol.BootReasonEntry;
import dev.rhizome.proto.Protocol.BootReport;
import dev.rhizome.proto.Protocol.BootSummary;
import dev.rhizome.proto.Protocol.ProviderModule;
import dev.rhizome.proto.Protocol.RescueAction;
import dev.rhizome.proto.Protocol.RescueRecord;
import dev.rhizome.proto.Protocol.RescueResult;
import dev.rhizome.proto.Protocol.RescueStatus;

/**
 * Boot &amp; rescue (docs/RESCUE.md), like {@code rhizome boot} and {@code rhizome rescue}: this
 * boot's timeline and boot reason, the Rhizome logs of earlier boots and the last kernel log
 * (boot.read), and the rescue actions: disable every Rhizome module, disable every root
 * provider module, undo the last rescue, kill switch. Those need the dangerous capability
 * {@code rescue}: each opens its own session asking for it after a confirmation; a daemon that
 * does not give it to the manager gets a refusal with the CLI command to copy.
 */
final class BootRescueTab extends MainActivity.Tab {
    private LinearLayout content;
    /** Which boot is shown: 0 = this one, N = archived boot N. */
    private int previous;
    /** Log shown below the timeline: index into the report's logs, then its kernel logs. */
    private int logIndex;
    private BootReport report;
    private RescueStatus status;
    private String reportError = "", statusError = "";

    BootRescueTab(MainActivity a) {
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
        view();
        final int prev = previous;
        call(c -> Daemon.bootReport(c, prev, true), (h, r) -> {
            report = r;
            reportError = "";
            render();
        }, e -> {
            report = null;
            reportError = Daemon.explain(e);
            render();
        });
        loadStatus();
    }

    private void loadStatus() {
        call(Daemon::rescueStatus, (h, s) -> {
            status = s;
            statusError = "";
            render();
        }, e -> {
            status = null;
            statusError = Daemon.explain(e);
            render();
        });
    }

    private void render() {
        content.removeAllViews();
        content.addView(Ui.header(a, "Boot & rescue"));
        renderRescue();
        renderBoot();
    }

    // ---- rescue

    private void renderRescue() {
        LinearLayout card = Ui.card(a, "Rescue");
        content.addView(card);
        if (status == null) {
            card.addView(Ui.muted(a, statusError.isEmpty() ? "Loading…" : statusError, 13));
            return;
        }
        BootGuard g = status.getGuard();
        Ui.row(card, "Kill switch", status.getKillswitch() ? "ON: the daemon does not start at boot" : "off");
        if (status.hasGuard()) Ui.row(card, "Reboot guard", g.getCount() + " of " + g.getLimit() + " short boots in a row");
        Ui.row(card, "Rhizome modules", status.getRhizomeModulesCount() == 0 ? "none enabled" : String.join(", ", status.getRhizomeModulesList()));
        int enabled = 0;
        for (ProviderModule m : status.getProviderModulesList()) if (!m.getDisabled() && !m.getRhizome() && !m.getRemove()) enabled++;
        Ui.row(card, "Root modules", status.getProviderModulesCount() + " installed, " + enabled + " enabled besides Rhizome"
                + (provider(status).isEmpty() ? "" : " (" + provider(status) + ")"));
        StringBuilder mods = new StringBuilder();
        for (ProviderModule m : status.getProviderModulesList()) {
            mods.append(m.getRemove() ? "✕ " : m.getDisabled() ? "○ " : "● ").append(m.getId());
            if (!m.getName().isEmpty()) mods.append("  ").append(m.getName());
            if (m.getRhizome()) mods.append("  [Rhizome]");
            if (m.getDisabledByRescue()) mods.append("  [disabled by rescue]");
            mods.append('\n');
        }
        if (mods.length() > 0) card.addView(Ui.mono(a, mods.toString().trim(), 12));
        boolean pending = status.hasPending() && (status.getPending().getProviderModulesCount() > 0 || status.getPending().getRhizomeModulesCount() > 0);
        if (pending) card.addView(Ui.colored(a, "Pending rescue: " + describe(status.getPending()), 13, Ui.AMBER));
        for (String n : status.getNotesList()) card.addView(Ui.muted(a, n, 12));

        Button rhz = Ui.button(a, "Disable all Rhizome modules");
        rhz.setOnClickListener(v -> confirmDisable(false));
        card.addView(rhz);
        Button prov = Ui.button(a, "Disable all root modules (provider)…");
        prov.setTextColor(Ui.RED);
        prov.setOnClickListener(v -> confirmDisable(true));
        card.addView(prov);
        Button undo = Ui.button(a, "Undo last rescue");
        undo.setEnabled(pending);
        undo.setOnClickListener(v -> Ui.confirm(a, "Undo last rescue",
                "Re-enables exactly what rescue disabled: " + describe(status.getPending())
                        + ".\n\nModules you had disabled yourself stay disabled. Root modules run again from the next reboot.",
                "Undo", true, () -> change("Undo last rescue", Daemon::rescueRestore)));
        card.addView(undo);
        boolean ks = status.getKillswitch();
        Button kill = Ui.button(a, ks ? "Turn the kill switch off" : "Turn the kill switch on");
        kill.setOnClickListener(v -> Ui.confirm(a, ks ? "Kill switch off" : "Kill switch on",
                ks ? "The Rhizome daemon starts again at the next boot."
                        : "The Rhizome daemon will not be started (or restarted) until the kill switch is removed. "
                        + "The manager, module apps and the CLI cannot reach it after the next reboot.\n\n"
                        + "Remove it later with:\nrhizome rescue killswitch off --confirm\nor: adb shell su -c rm /data/adb/rhizome/disable",
                ks ? "Turn off" : "Turn on", !ks, () -> change("Kill switch", c -> Daemon.killswitch(c, !ks))));
        card.addView(kill);
    }

    /** The root provider's name, or "" when the daemon could not tell ("unknown"). */
    private static String provider(RescueStatus s) {
        String p = s.getProvider();
        return "unknown".equals(p) ? "" : p;
    }

    private static String describe(RescueRecord p) {
        List<String> parts = new ArrayList<>();
        if (p.getProviderModulesCount() > 0) parts.add("root modules " + String.join(", ", p.getProviderModulesList()));
        if (p.getRhizomeModulesCount() > 0) parts.add("Rhizome modules " + String.join(", ", p.getRhizomeModulesList()));
        return parts.isEmpty() ? "nothing" : String.join("; ", parts);
    }

    private void confirmDisable(boolean provider) {
        if (!provider) {
            Ui.confirm(a, "Disable all Rhizome modules",
                    "Every enabled Rhizome module is disabled now: its access is revoked and its root worker stops.\n\n"
                            + "“Undo last rescue” puts them back exactly as they were.",
                    "Disable all", true, () -> change("Disable Rhizome modules", c -> Daemon.rescueDisable(c, false)));
            return;
        }
        StringBuilder list = new StringBuilder();
        for (ProviderModule m : status.getProviderModulesList()) {
            if (m.getRhizome() || m.getDisabled() || m.getRemove()) continue;
            list.append("• ").append(m.getId()).append(m.getName().isEmpty() ? "" : " (" + m.getName() + ")").append('\n');
        }
        if (list.length() == 0) {
            Ui.info(a, "Nothing to disable", "Every root module except Rhizome is already disabled.");
            return;
        }
        Ui.confirm(a, "Disable ALL root modules?",
                "This disables every " + (provider(status).isEmpty() ? "root provider" : provider(status))
                        + " module except Rhizome itself, from the next reboot on:\n\n" + list
                        + "\nOnly for recovering from a bad module: Zygisk / LSPosed / hiding modules and everything they do stop "
                        + "after the reboot. Root itself and Rhizome keep working, and “Undo last rescue” removes exactly these "
                        + "disable markers again.",
                "Disable all", true, () -> change("Disable root modules", c -> Daemon.rescueDisable(c, true)));
    }

    /** A change in its own session that asks for the dangerous capability rescue. */
    private void change(String title, Daemon.Call<RescueResult> op) {
        a.job(Daemon.caps("rescue"), Daemon.SLOW_MS, op, (h, r) -> {
            StringBuilder sb = new StringBuilder();
            for (RescueAction x : r.getActionsList()) {
                sb.append(x.getAction()).append("  ").append(x.getTarget());
                if (!x.getDetail().isEmpty()) sb.append("\n    ").append(x.getDetail());
                sb.append('\n');
            }
            if (!r.getNote().isEmpty()) sb.append('\n').append(r.getNote());
            Ui.info(a, title, sb.toString().trim());
            if (r.hasStatus()) {
                status = r.getStatus();
                render();
            } else {
                loadStatus();
            }
        }, e -> Ui.error(a, title, e));
    }

    // ---- boot report

    private void renderBoot() {
        LinearLayout pick = Ui.vertical(a);
        content.addView(pick);
        List<String> names = new ArrayList<>();
        names.add("This boot");
        if (report != null) for (BootSummary s : report.getArchivedList()) names.add("Boot −" + s.getIndex());
        Button[] segs = Ui.segments(pick, names.toArray(new String[0]), i -> {
            previous = i;
            logIndex = 0;
            refresh();
        });
        if (previous < segs.length) Ui.select(segs, previous);

        LinearLayout card = Ui.card(a, previous == 0 ? "This boot" : "Boot −" + previous);
        content.addView(card);
        if (report == null) {
            card.addView(Ui.muted(a, reportError.isEmpty() ? "Loading…" : reportError, 13));
            return;
        }
        BootSummary b = report.getBoot();
        if (b.getBtimeS() > 0) Ui.row(card, "Started", Ui.time(b.getBtimeS() * 1000));
        if (b.getLastLogMs() > 0) Ui.row(card, "Ended about", Ui.time(b.getLastLogMs()));
        BootReason r = report.getReason();
        Ui.row(card, "Boot reason", r.getSystem().isEmpty() ? r.getBootloader() : r.getSystem());
        if (!r.getBootloader().isEmpty()) Ui.row(card, "Bootloader", r.getBootloader());
        if (!r.getLast().isEmpty()) Ui.row(card, "Before that", r.getLast());
        if (r.getHistoryCount() > 0) {
            StringBuilder hist = new StringBuilder();
            int n = 0;
            for (BootReasonEntry e : r.getHistoryList()) {
                if (n++ == 6) break;
                hist.append(e.getTimeS() > 0 ? Ui.time(e.getTimeS() * 1000) : "?").append("  ").append(e.getReason()).append('\n');
            }
            card.addView(Ui.muted(a, "History", 13));
            card.addView(Ui.mono(a, hist.toString().trim(), 12));
        }

        LinearLayout tl = Ui.card(a, "Timeline");
        content.addView(tl);
        tl.addView(Ui.muted(a, "Seconds after the kernel started. Init services are in the CLI's --json.", 12));
        StringBuilder sb = new StringBuilder();
        int hidden = 0;
        for (BootEvent e : report.getTimelineList()) {
            if (e.getName().startsWith("service ") && !notable(e.getName().substring(8))) {
                hidden++;
                continue;
            }
            String at = e.getSinceBootMs() >= 0 ? String.format(Locale.US, "%8.2fs", e.getSinceBootMs() / 1000.0) : "         ";
            sb.append(at).append("  ").append(e.getName());
            if (e.getDurationMs() >= 0) sb.append(" (").append(e.getDurationMs()).append(" ms)");
            if (!e.getDetail().isEmpty() && !e.getDetail().equals(e.getName())) sb.append("\n           ").append(e.getDetail());
            sb.append('\n');
        }
        if (hidden > 0) sb.append("(+").append(hidden).append(" other init services)");
        TextView t = Ui.mono(a, sb.toString().trim(), 11);
        t.setTextIsSelectable(true);
        tl.addView(t);

        List<BootLog> logs = new ArrayList<>(report.getLogsList());
        logs.addAll(report.getKmsgList());
        LinearLayout lc = Ui.card(a, report.getLogsFrom() > 0 ? "Logs of boot −" + report.getLogsFrom() : "Logs");
        content.addView(lc);
        if (logs.isEmpty()) {
            lc.addView(Ui.muted(a, "No archived logs yet.", 13));
        } else {
            String[] ln = new String[logs.size()];
            for (int i = 0; i < ln.length; i++) ln[i] = logs.get(i).getName();
            Button[] ls = Ui.segments(lc, ln, i -> {
                logIndex = i;
                render();
            });
            if (logIndex >= logs.size()) logIndex = 0;
            Ui.select(ls, logIndex);
            BootLog l = logs.get(logIndex);
            lc.addView(Ui.muted(a, l.getPath() + " · " + Ui.bytes(l.getSize()) + (l.getTruncated() ? " · end shown" : ""), 12));
            TextView lt = Ui.text(a, l.getText().isEmpty() ? "(empty)" : l.getText(), 11);
            lt.setTypeface(Typeface.MONOSPACE);
            lt.setTextIsSelectable(true);
            lc.addView(lt);
        }
        for (String n : report.getNotesList()) content.addView(Ui.muted(a, "• " + n, 12));
    }

    private static final String[] NOTABLE = {"logd", "servicemanager", "vold", "adbd", "surfaceflinger", "zygote", "zygote64", "bootanim", "netd"};

    private static boolean notable(String svc) {
        for (String s : NOTABLE) if (s.equals(svc)) return true;
        return false;
    }
}
