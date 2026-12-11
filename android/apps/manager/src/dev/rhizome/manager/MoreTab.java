package dev.rhizome.manager;

import android.view.View;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

/** More: a menu of the less frequent screens, one open at a time. */
final class MoreTab extends HostTab {
    static final int PROCESSES = 0, MODULES = 1, LOGS = 2, CAPABILITIES = 3, ACCESS = 4, ADVANCED = 5, STORE = 6, BOOT = 7, BACKUP = 8, TERMINAL = 9, SHIZUKU = 10, HELP = 11, SETTINGS = 12, NOROOT = 13;
    private static final String[] NAMES = {"Processes", "Modules", "Logs", "Capabilities", "App access", "Advanced mode", "Store", "Boot & rescue", "Backup & restore", "Terminal", "Shizuku", "Setup & bug report", "Settings", "No-root mode"};
    private static final String[] HINTS = {
            "Running processes: sort, search, tree, live monitor, details, signals",
            "Rhizome modules: enable, permissions, sources, root operations, logs",
            "Daemon, crash, supervisor, operations, helper and module logs",
            "What this device supports and what the manager may use",
            "Apps that use Rhizome: approve requests, revoke access",
            "Let the manager do the dangerous actions: installs, file writes, signals, rescue, backups (off by default)",
            "Find, install and update modules from signed repositories",
            "Boot timeline and reason, earlier boots' logs, disable bad modules, kill switch",
            "Back up apps with their data into a folder; restore .rzb backups",
            "Shell or root shell on the device (advanced tier, off by default)",
            "Shizuku apps: shell or root access through Rhizome, per app",
            "Module status, get the module zip, share a bug report",
            "Daemon settings (terminal, log level, ...) and update check",
            "Use Rhizome without root, as shell (through Shizuku or a computer)",
    };
    private TextView accessHint;
    private TextView advancedHint;

    MoreTab(MainActivity a) {
        super(a, NAMES, true);
    }

    @Override
    MainActivity.Tab[] children() {
        return new MainActivity.Tab[]{new ProcessesTab(a), new ModulesTab(a), new LogsTab(a), new CapabilitiesTab(a), new GrantsTab(a), new AdvancedTab(a), new StoreTab(a), new BootRescueTab(a), new BackupTab(a), new TerminalTab(a), new ShizukuTab(a), new HelpTab(a), new SettingsTab(a), new NoRootSetup(a)};
    }

    LogsTab logs() {
        view();
        return (LogsTab) kids[LOGS];
    }

    @Override
    View menuView() {
        ScrollView s = new ScrollView(a);
        LinearLayout content = Ui.page(a);
        content.addView(Ui.header(a, "More"));
        for (int i = 0; i < NAMES.length; i++) {
            final int idx = i;
            LinearLayout row = Ui.vertical(a);
            row.setPadding(0, dp(12), 0, dp(12));
            Ui.tappable(row);
            row.setOnClickListener(v -> open(idx));
            row.addView(Ui.bold(a, NAMES[i], 17));
            TextView hint = Ui.muted(a, HINTS[i], 13);
            row.addView(hint);
            if (i == ACCESS) accessHint = hint;
            if (i == ADVANCED) advancedHint = hint;
            content.addView(Ui.divider(a));
            content.addView(row);
        }
        s.addView(content);
        return s;
    }

    @Override
    void onMenuRefresh() {
        // Show waiting approvals in the menu.
        call(Daemon::list, (h, l) -> {
            if (accessHint == null) return;
            if (l.getPendingCount() > 0) {
                accessHint.setText(l.getPendingCount() + " waiting for approval");
                accessHint.setTextColor(Ui.AMBER);
                accessHint.setAlpha(1f);
            } else {
                accessHint.setText(HINTS[ACCESS]);
            }
        }, e -> { });
        call(Daemon::advancedGet, (h, m) -> {
            if (advancedHint == null || m == null) return;
            if (m.getEnabled()) {
                advancedHint.setText("ON: " + String.join(", ", m.getCapabilitiesList()));
                advancedHint.setTextColor(Ui.AMBER);
                advancedHint.setAlpha(1f);
            } else {
                advancedHint.setText(HINTS[ADVANCED]);
            }
        }, e -> { });
    }
}
