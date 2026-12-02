package dev.rhizome.manager;

import android.view.View;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

/** More: a menu of the less frequent screens, one open at a time. */
final class MoreTab extends HostTab {
    static final int PROCESSES = 0, MODULES = 1, LOGS = 2, CAPABILITIES = 3, ACCESS = 4, BOOT = 5;
    private static final String[] NAMES = {"Processes", "Modules", "Logs", "Capabilities", "App access", "Boot & rescue"};
    private static final String[] HINTS = {
            "Running processes: sort, search, tree, live monitor, details, signals",
            "Rhizome modules: enable, permissions, sources, root operations, logs",
            "Daemon, crash, supervisor, operations, helper and module logs",
            "What this device supports and what the manager may use",
            "Apps that use Rhizome: approve requests, revoke access",
            "Boot timeline and reason, earlier boots' logs, disable bad modules, kill switch",
    };
    private TextView accessHint;

    MoreTab(MainActivity a) {
        super(a, NAMES, true);
    }

    @Override
    MainActivity.Tab[] children() {
        return new MainActivity.Tab[]{new ProcessesTab(a), new ModulesTab(a), new LogsTab(a), new CapabilitiesTab(a), new GrantsTab(a), new BootRescueTab(a)};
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
    }
}
