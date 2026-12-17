package dev.rhizome.manager;

import android.app.AlertDialog;
import android.content.DialogInterface;
import android.graphics.Typeface;
import android.view.Gravity;
import android.view.View;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import dev.rhizome.client.Capabilities;
import dev.rhizome.proto.Protocol.ModuleInfo;
import dev.rhizome.proto.Protocol.ModuleList;

/**
 * LSPosed-style modules (modules.list / modules.enable / modules.disable): a list, and a detail
 * view where the user chooses the module's capabilities and enables or disables it. A root
 * module is enabled with allow_root only after an explicit "runs as root" confirmation.
 */
final class ModulesTab extends MainActivity.Tab {
    private ScrollView scroll;
    private LinearLayout content;
    private ModuleList last;
    /** Package shown in the detail view; null = the list. */
    private String detail;
    private boolean busy;

    ModulesTab(MainActivity a) {
        super(a);
    }

    @Override
    View build() {
        scroll = new ScrollView(a);
        content = Ui.page(a);
        content.addView(Ui.muted(a, "Loading modules…", 14));
        scroll.addView(content);
        return scroll;
    }

    @Override
    void refresh() {
        busy = false; // a call dropped by a tab switch must not lock the buttons
        call(Daemon::modules, (h, l) -> {
            last = l;
            render();
        }, this::renderError);
    }

    @Override
    boolean back() {
        if (detail == null) return false;
        detail = null;
        render();
        return true;
    }

    private void render() {
        if (last == null) return;
        ModuleInfo m = detail == null ? null : find(detail);
        if (m == null) {
            detail = null;
            renderList();
        } else {
            renderDetail(m);
        }
    }

    private ModuleInfo find(String pkg) {
        for (ModuleInfo m : last.getModulesList()) {
            if (m.getPackage().equals(pkg)) return m;
        }
        return null;
    }

    private void renderError(Exception e) {
        content.removeAllViews();
        if (Daemon.unsupported(e)) {
            content.addView(Ui.header(a, "Modules"));
            content.addView(Ui.text(a, "Modules need a newer Rhizome module. Update the Rhizome module in your "
                    + "root manager and reboot.", 14));
        } else {
            content.addView(Ui.colored(a, Daemon.explain(e), 14, Ui.RED));
        }
        Button retry = Ui.button(a, "Retry");
        retry.setOnClickListener(v -> refresh());
        content.addView(retry, Ui.wrap());
    }

    // ---- list

    private void renderList() {
        content.removeAllViews();
        content.addView(Ui.header(a, "Modules"));
        content.addView(Ui.muted(a, "Modules are apps that extend Rhizome. A new module starts disabled; "
                + "tap it to choose its permissions and enable it.", 13));
        if (last.getModulesCount() == 0) {
            TextView none = Ui.text(a, "No modules installed.", 14);
            none.setPadding(0, dp(16), 0, 0);
            content.addView(none);
        }
        for (ModuleInfo m : last.getModulesList()) {
            content.addView(Ui.divider(a));
            content.addView(moduleRow(m));
        }
        Button refresh = Ui.button(a, "Refresh");
        refresh.setOnClickListener(v -> refresh());
        LinearLayout.LayoutParams lp = Ui.wrap();
        lp.topMargin = dp(16);
        content.addView(refresh, lp);
        scroll.scrollTo(0, 0);
    }

    private View moduleRow(ModuleInfo m) {
        LinearLayout row = new LinearLayout(a);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPadding(0, dp(10), 0, dp(10));
        Ui.tappable(row);
        row.setOnClickListener(v -> {
            detail = m.getPackage();
            render();
            scroll.scrollTo(0, 0);
        });
        ImageView icon = new ImageView(a);
        icon.setImageDrawable(Daemon.icon(a, m.getPackage()));
        row.addView(icon, new LinearLayout.LayoutParams(dp(40), dp(40)));
        LinearLayout texts = Ui.vertical(a);
        texts.setPadding(dp(12), 0, 0, 0);
        texts.addView(Ui.bold(a, name(m) + version(m), 16));
        texts.addView(Ui.muted(a, m.getPackage(), 12));
        if (!m.getDescription().isEmpty()) texts.addView(Ui.text(a, m.getDescription(), 13));
        texts.addView(stateView(m));
        if (m.getHasRootWorker()) texts.addView(Ui.colored(a, "Runs code as root", 12, Ui.AMBER));
        row.addView(texts, Ui.weight(1f));
        return row;
    }

    private static String name(ModuleInfo m) {
        return m.getName().isEmpty() ? m.getPackage() : m.getName();
    }

    private static String version(ModuleInfo m) {
        return m.getVersionName().isEmpty() ? "" : "  " + m.getVersionName();
    }

    private TextView stateView(ModuleInfo m) {
        String problem = m.getProblem().isEmpty() ? "" : ": " + m.getProblem();
        switch (m.getState()) {
            case "enabled":
                return Ui.colored(a, "Enabled" + (m.getRootEnabled() ? " (root worker allowed)" : ""), 13, Ui.GREEN);
            case "disabled":
                return Ui.muted(a, "Disabled", 13);
            case "signer_changed":
                return Ui.colored(a, "Disabled: the signing certificate changed" + problem, 13, Ui.RED);
            case "invalid":
                return Ui.colored(a, "Invalid" + problem, 13, Ui.RED);
            default:
                return Ui.muted(a, m.getState() + problem, 13);
        }
    }

    // ---- detail

    private void renderDetail(ModuleInfo m) {
        content.removeAllViews();
        Button backBtn = Ui.flat(a, "‹  All modules");
        backBtn.setOnClickListener(v -> back());
        content.addView(backBtn, Ui.wrap());

        LinearLayout head = new LinearLayout(a);
        head.setGravity(Gravity.CENTER_VERTICAL);
        ImageView icon = new ImageView(a);
        icon.setImageDrawable(Daemon.icon(a, m.getPackage()));
        head.addView(icon, new LinearLayout.LayoutParams(dp(48), dp(48)));
        LinearLayout names = Ui.vertical(a);
        names.setPadding(dp(12), 0, 0, 0);
        names.addView(Ui.bold(a, name(m), 20));
        names.addView(Ui.muted(a, m.getPackage() + version(m)
                + (m.getVersionCode() != 0 ? " (" + m.getVersionCode() + ")" : ""), 12));
        head.addView(names, Ui.weight(1f));
        content.addView(head);

        if (!m.getDescription().isEmpty()) {
            TextView d = Ui.text(a, m.getDescription(), 14);
            d.setPadding(0, dp(12), 0, 0);
            content.addView(d);
        }
        TextView st = stateView(m);
        st.setPadding(0, dp(8), 0, 0);
        content.addView(st);

        if (m.getHasRootWorker()) {
            TextView w = Ui.colored(a, "⚠  This module runs code as root. Its worker can read and change "
                    + "anything on this device.", 14, Ui.RED);
            w.setPadding(0, dp(12), 0, 0);
            content.addView(w);
            if (m.getOperationsCount() > 0) {
                content.addView(Ui.muted(a, "Root operations: " + String.join(", ", m.getOperationsList()), 12));
            }
        }

        content.addView(Ui.header(a, "Permissions"));
        boolean editable = !"invalid".equals(m.getState());
        boolean enabled = "enabled".equals(m.getState());
        Map<String, CheckBox> boxes = new LinkedHashMap<>();
        if (m.getRequestedCapabilitiesCount() == 0) {
            content.addView(Ui.muted(a, "This module asks for no capabilities.", 13));
        }
        for (String cap : m.getRequestedCapabilitiesList()) {
            boolean dangerous = Capabilities.isDangerous(cap);
            CheckBox cb = new CheckBox(a);
            cb.setText(Capabilities.describe(cap) + (dangerous ? "  ⚠" : "") + "\n" + cap);
            if (dangerous) cb.setTextColor(Ui.RED);
            cb.setChecked(enabled ? m.getGrantedCapabilitiesList().contains(cap) : !dangerous);
            cb.setEnabled(editable);
            cb.setFilterTouchesWhenObscured(true);
            content.addView(cb);
            boxes.put(cap, cb);
        }

        LinearLayout buttons = new LinearLayout(a);
        buttons.setGravity(Gravity.END);
        buttons.setPadding(0, dp(16), 0, 0);
        if (enabled) {
            Button disable = Ui.secureButton(a, "Disable");
            disable.setOnClickListener(v -> apply(m, false, new ArrayList<>(), false));
            buttons.addView(disable);
        }
        if (editable) {
            Button enable = Ui.secureButton(a, enabled ? "Save" : "Enable");
            enable.setOnClickListener(v -> onEnable(m, checked(boxes)));
            buttons.addView(enable);
        }
        content.addView(buttons, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));

        if (m.getHasRootWorker() && m.getOperationsCount() > 0) operations(m);

        content.addView(Ui.header(a, "Details"));
        content.addView(Ui.muted(a, "Module API " + m.getApiVersion(), 12));
        content.addView(Ui.muted(a, m.getHasRootWorker() ? "Root module (has a worker run as root"
                + (m.getRootEnabled() ? ", allowed to run)" : ", not allowed to run)") : "Normal module (no root worker)", 12));
        if (m.getGrantedCapabilitiesCount() > 0) {
            content.addView(Ui.muted(a, "Granted: " + String.join(", ", m.getGrantedCapabilitiesList()), 12));
        }
        content.addView(Ui.muted(a, m.getSourcesCount() == 0 ? "Provides no diagnostics sources."
                : "Diagnostics source “module:" + m.getPackage() + "” for: " + String.join(", ", m.getSourcesList())
                + " (put it in a chain under Device › Sources)", 12));
        Button log = Ui.flat(a, "Module log  ›");
        log.setOnClickListener(v -> {
            a.more().logs().select("module:" + m.getPackage());
            a.more().open(MoreTab.LOGS);
        });
        content.addView(log, Ui.wrap());
        if (!m.getCertSha256().isEmpty()) {
            content.addView(Ui.muted(a, "Signing certificate SHA-256:", 12));
            TextView cert = Ui.text(a, m.getCertSha256(), 11);
            cert.setTypeface(Typeface.MONOSPACE);
            cert.setTextIsSelectable(true);
            content.addView(cert);
        }
    }

    /** Call a root module operation mod.<pkg>.<op> (rhizome mod <pkg> <op> --payload ...). */
    private void operations(ModuleInfo m) {
        content.addView(Ui.header(a, "Call a root operation"));
        String[] ops = m.getOperationsList().toArray(new String[0]);
        int[] which = {0};
        content.addView(Ui.spinner(a, ops, 0, i -> which[0] = i), new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        android.widget.EditText payload = Ui.input(a, "Payload (UTF-8 text, optional)");
        payload.setSingleLine(false);
        content.addView(payload, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        TextView result = Ui.mono(a, "", 12);
        Button call = Ui.secureButton(a, "Call");
        call.setOnClickListener(v -> {
            String op = ops[which[0]];
            byte[] body = payload.getText().toString().getBytes(java.nio.charset.StandardCharsets.UTF_8);
            result.setText("Calling mod." + m.getPackage() + "." + op + "…");
            a.job(Daemon.caps("mod." + m.getPackage()), Daemon.SLOW_MS, c -> Daemon.moduleCall(c, m.getPackage(), op, body), (h, r) -> {
                String text = Daemon.utf8(r);
                result.setText(text != null ? (text.isEmpty() ? "(empty result)" : text) : Daemon.hex(r) + "\n(hex, " + r.length + " bytes)");
            }, e -> {
                result.setText("");
                Ui.error(a, "Call failed", e);
            });
        });
        content.addView(call, Ui.wrap());
        content.addView(result);
        content.addView(Ui.muted(a, "The module's worker runs the operation as root; the result is shown as UTF-8 or hex. "
                + "The capability mod." + m.getPackage() + " is dangerous: the daemon decides whether the manager may call it.", 12));
    }

    private static List<String> checked(Map<String, CheckBox> boxes) {
        List<String> out = new ArrayList<>();
        for (Map.Entry<String, CheckBox> e : boxes.entrySet()) {
            if (e.getValue().isChecked()) out.add(e.getKey());
        }
        return out;
    }

    private void onEnable(ModuleInfo m, List<String> caps) {
        if (busy) return;
        if (m.getRequestedCapabilitiesCount() > 0 && caps.isEmpty()) {
            // An empty list means "the default set" to the daemon, not "nothing".
            Toast.makeText(a, "Choose at least one permission, or keep the module disabled.", Toast.LENGTH_LONG).show();
            return;
        }
        boolean signerChanged = "signer_changed".equals(m.getState());
        if (!m.getHasRootWorker() && !signerChanged) {
            apply(m, true, caps, false);
            return;
        }
        StringBuilder msg = new StringBuilder();
        if (m.getHasRootWorker()) {
            msg.append("This module runs code as root. A root module can read and change all data on this "
                    + "device and modify the system. Only enable it if you trust its developer.\n\n");
        }
        if (signerChanged) {
            msg.append("This module is now signed with a different certificate than the one you enabled. "
                    + "It may come from someone else.\n\n");
        }
        msg.append(name(m)).append("\n").append(m.getPackage());
        if (!m.getCertSha256().isEmpty()) {
            msg.append("\nCertificate ").append(m.getCertSha256(), 0, Math.min(16, m.getCertSha256().length())).append("…");
        }
        if (a.isFinishing() || a.isDestroyed()) return;
        AlertDialog d = new AlertDialog.Builder(a)
                .setTitle(m.getHasRootWorker() ? "Run code as root?" : "Trust the new signer?")
                .setMessage(msg.toString())
                .setNegativeButton("Cancel", null)
                .setPositiveButton(m.getHasRootWorker() ? "Enable as root" : "Enable",
                        (dlg, which) -> apply(m, true, caps, m.getHasRootWorker()))
                .create();
        d.setOnShowListener(x -> {
            Button ok = d.getButton(DialogInterface.BUTTON_POSITIVE);
            ok.setFilterTouchesWhenObscured(true);
            ok.setEnabled(false);
            ok.postDelayed(() -> ok.setEnabled(true), 1000); // no accidental double tap
        });
        d.show();
    }

    private void apply(ModuleInfo m, boolean enable, List<String> caps, boolean allowRoot) {
        if (busy) return;
        busy = true;
        Toast.makeText(a, (enable ? "Enabling " : "Disabling ") + name(m) + "…", Toast.LENGTH_SHORT).show();
        call(c -> Daemon.setModuleEnabled(c, m.getPackage(), enable, caps, allowRoot), (h, l) -> {
            busy = false;
            last = l;
            render();
            Toast.makeText(a, name(m) + (enable ? " enabled" : " disabled"), Toast.LENGTH_SHORT).show();
        }, e -> {
            busy = false;
            String why = Daemon.unsupported(e) ? "Modules need a newer Rhizome module." : Daemon.explain(e);
            Toast.makeText(a, why, Toast.LENGTH_LONG).show();
            if (Daemon.timedOut(e)) refresh(); // it may have happened: show what the daemon says now
        });
    }
}
