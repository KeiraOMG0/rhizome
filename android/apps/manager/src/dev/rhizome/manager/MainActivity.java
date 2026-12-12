package dev.rhizome.manager;

import android.app.Activity;
import android.app.KeyguardManager;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.graphics.Typeface;
import android.net.Uri;
import android.os.Bundle;
import android.view.View;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.function.Consumer;

/**
 * The all-in-one manager, five bottom tabs sized for narrow phones:
 * Home (status, waiting approvals), Apps (installed apps), Files (file browser),
 * Device (diagnostics, live performance, Perfetto, sources) and More (Processes, Modules, Logs,
 * Capabilities, App access, Advanced mode). Device and More host sub-screens ({@link HostTab}); Back first
 * leaves a detail view, then a sub-screen, then goes Home.
 *
 * Every daemon call runs off the main thread; results for a screen that is no longer shown
 * (or a destroyed activity) are dropped. Long jobs (uploads, downloads, traces, live streams)
 * are cancellable and are cancelled when the activity goes away.
 */
public final class MainActivity extends Activity {
    static final int HOME = 0, APPS = 1, FILES = 2, DEVICE = 3, MORE = 4;
    private static final String[] NAMES = {"Home", "Apps", "Files", "Device", "More"};

    private FrameLayout body;
    private final Button[] bar = new Button[NAMES.length];
    private Tab[] tabs;
    private int current = -1;
    /** Bumped on every screen switch and on destroy: callbacks from before are ignored. */
    private int gen;
    /** Between onResume and onPause (live views poll only then). */
    private boolean resumed;
    private final Set<Daemon.Job> jobs = new HashSet<>();
    /** The Storage Access Framework request in flight (one at a time). */
    private Consumer<Uri> pendingPick;
    private static final int REQ_DOCUMENT = 41;
    /** The device-credential confirmation in flight (one at a time). */
    private Runnable pendingCredential;
    private static final int REQ_CREDENTIAL = 42;
    /** Folder (ACTION_OPEN_DOCUMENT_TREE) and multi-document picks (backup & restore). */
    private Consumer<Intent> pendingIntent;
    private static final int REQ_INTENT = 44;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        NoRootSetup.install(this); // no-root mode (docs/NOROOT.md): sessions through Shizuku when turned on
        LinearLayout root = Ui.vertical(this);
        root.setFitsSystemWindows(true);
        body = new FrameLayout(this);
        root.addView(body, new LinearLayout.LayoutParams(Ui.MATCH, 0, 1f));
        root.addView(Ui.divider(this));
        LinearLayout nav = new LinearLayout(this);
        nav.setOrientation(LinearLayout.HORIZONTAL);
        for (int i = 0; i < NAMES.length; i++) {
            final int idx = i;
            Button b = Ui.flat(this, NAMES[i]);
            b.setPadding(0, b.getPaddingTop(), 0, b.getPaddingBottom());
            b.setOnClickListener(v -> select(idx, true));
            nav.addView(b, Ui.weight(1f));
            bar[i] = b;
        }
        root.addView(nav, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        setContentView(root);

        tabs = new Tab[]{new HomeTab(this), new AppsTab(this), new FilesTab(this), new DeviceTab(this), new MoreTab(this)};
        int tab = state != null ? state.getInt("tab", HOME) : HOME;
        select(tab >= 0 && tab < tabs.length ? tab : HOME, false); // onResume loads it
        if (state == null) Updates.autoCheck(this); // opt-in only (More › Settings), at most daily
        if (state == null) releaseOldTreeGrants();
    }

    @Override
    protected void onResume() {
        super.onResume();
        resumed = true;
        tabs[current].refresh();
    }

    @Override
    protected void onPause() {
        resumed = false;
        super.onPause();
    }

    /** Whether {@code t} is on screen right now (activity resumed, its tab / sub-screen selected). */
    boolean showing(Tab t) {
        return resumed && current >= 0 && tabs[current].shows(t) && !isFinishing() && !isDestroyed();
    }

    @Override
    protected void onSaveInstanceState(Bundle out) {
        super.onSaveInstanceState(out);
        out.putInt("tab", current);
    }

    @Override
    protected void onDestroy() {
        gen++;
        for (Daemon.Job j : jobs) j.cancel();
        jobs.clear();
        super.onDestroy();
    }

    void select(int idx, boolean load) {
        if (idx == current) {
            if (load) tabs[idx].refresh();
            return;
        }
        gen++;
        current = idx;
        body.removeAllViews();
        body.addView(tabs[idx].view(), new FrameLayout.LayoutParams(Ui.MATCH, Ui.MATCH));
        for (int i = 0; i < bar.length; i++) {
            bar[i].setSelected(i == idx);
            bar[i].setTypeface(i == idx ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
            bar[i].setAlpha(i == idx ? 1f : 0.6f);
        }
        if (load) tabs[idx].refresh();
    }

    /** Opens a screen of the More tab (e.g. App access from Home's approval banner). */
    MoreTab more() {
        return (MoreTab) tabs[MORE];
    }

    void openMore(int screen) {
        select(MORE, false);
        more().open(screen);
    }

    /** Drops the callbacks of calls started for the screen that is being replaced. */
    void invalidate() {
        gen++;
    }

    @Override
    @SuppressWarnings("deprecation") // targetSdk 34 without enableOnBackInvokedCallback: still called
    public void onBackPressed() {
        if (tabs[current].back()) return;
        if (current != HOME) {
            select(HOME, true);
            return;
        }
        super.onBackPressed();
    }

    /** Runs a daemon call off the main thread; the callback runs only if this screen is still shown. */
    <T> void call(Daemon.Call<T> call, Daemon.Ok<T> ok, Consumer<Exception> failed) {
        call(Daemon.CAPS, Daemon.TIMEOUT_MS, call, ok, failed);
    }

    <T> void call(List<String> caps, int timeoutMs, Daemon.Call<T> call, Daemon.Ok<T> ok, Consumer<Exception> failed) {
        final int g = gen;
        Daemon.run(caps, timeoutMs, call, Daemon.done((h, r) -> {
            if (live(g)) ok.ok(h, r);
        }, e -> {
            if (live(g)) failed.accept(e);
        }));
    }

    /**
     * A long, cancellable job. Its callbacks run while the activity lives, even if the user
     * switched screens meanwhile (jobs that change the device show a modal progress dialog).
     */
    <T> Daemon.Job job(List<String> caps, int timeoutMs, Daemon.Call<T> call, Daemon.Ok<T> ok, Consumer<Exception> failed) {
        Daemon.Job[] self = new Daemon.Job[1];
        self[0] = Daemon.job(caps, timeoutMs, call, Daemon.done((h, r) -> {
            jobs.remove(self[0]);
            if (!isDestroyed()) ok.ok(h, r);
        }, e -> {
            jobs.remove(self[0]);
            if (!isDestroyed()) failed.accept(e);
        }));
        jobs.add(self[0]);
        return self[0];
    }

    boolean live(int g) {
        return g == gen && !isFinishing() && !isDestroyed();
    }

    /** ACTION_OPEN_DOCUMENT for one file of {@code mimeTypes}; {@code picked} gets its Uri. */
    void openDocument(String[] mimeTypes, Consumer<Uri> picked) {
        Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        i.addCategory(Intent.CATEGORY_OPENABLE);
        i.setType(mimeTypes.length == 1 ? mimeTypes[0] : "*/*");
        if (mimeTypes.length > 1) i.putExtra(Intent.EXTRA_MIME_TYPES, mimeTypes);
        document(i, picked);
    }

    /** ACTION_CREATE_DOCUMENT with a suggested name; {@code created} gets the new document's Uri. */
    void createDocument(String mime, String name, Consumer<Uri> created) {
        Intent i = new Intent(Intent.ACTION_CREATE_DOCUMENT);
        i.addCategory(Intent.CATEGORY_OPENABLE);
        i.setType(mime);
        i.putExtra(Intent.EXTRA_TITLE, name);
        document(i, created);
    }

    @SuppressWarnings("deprecation") // startActivityForResult: plain framework Activity, no AndroidX
    private void document(Intent i, Consumer<Uri> then) {
        pendingPick = then;
        try {
            startActivityForResult(i, REQ_DOCUMENT);
        } catch (ActivityNotFoundException e) {
            pendingPick = null;
            Ui.toast(this, "No document picker on this device");
        }
    }

    /**
     * Asks for the device's lock-screen credential (PIN, pattern, password or biometric
     * fallback) and runs {@code confirmed} only when the user passed it. Returns false, running
     * nothing, when the device has no secure lock screen (the caller then asks for a typed
     * confirmation instead).
     */
    @SuppressWarnings("deprecation") // createConfirmDeviceCredentialIntent: no AndroidX/BiometricPrompt dependency
    boolean confirmCredential(String title, String description, Runnable confirmed) {
        KeyguardManager km = getSystemService(KeyguardManager.class);
        if (km == null || !km.isDeviceSecure()) return false;
        Intent i = km.createConfirmDeviceCredentialIntent(title, description);
        if (i == null) return false;
        pendingCredential = confirmed;
        try {
            startActivityForResult(i, REQ_CREDENTIAL);
        } catch (ActivityNotFoundException e) {
            pendingCredential = null;
            Ui.toast(this, "Cannot show the lock screen check");
        }
        return true;
    }

    /**
     * ACTION_OPEN_DOCUMENT_TREE; {@code picked} gets the tree Uri. The folder is asked for at each
     * backup and used right away, so the access is not persisted (no takePersistableUriPermission):
     * it ends with the app process, and the manager keeps no lasting access to a folder picked
     * once (docs/MANAGER.md "Android permissions and the prompts").
     */
    void openTree(Consumer<Uri> picked) {
        intent(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), data -> {
            Uri tree = data.getData();
            if (tree != null) picked.accept(tree);
        });
    }

    /**
     * Releases the lasting folder access that v0.13 and older took at every backup (each picked
     * folder was persisted and never released). Once per install, off the main thread.
     */
    private void releaseOldTreeGrants() {
        android.content.SharedPreferences p = getSharedPreferences("perms", MODE_PRIVATE);
        if (p.getBoolean("trees_released", false)) return;
        android.content.ContentResolver cr = getContentResolver();
        new Thread(() -> {
            for (android.content.UriPermission u : cr.getPersistedUriPermissions()) {
                int flags = (u.isReadPermission() ? Intent.FLAG_GRANT_READ_URI_PERMISSION : 0)
                        | (u.isWritePermission() ? Intent.FLAG_GRANT_WRITE_URI_PERMISSION : 0);
                try {
                    cr.releasePersistableUriPermission(u.getUri(), flags);
                } catch (SecurityException ignored) {
                    // already gone
                }
            }
            p.edit().putBoolean("trees_released", true).apply();
        }, "release-tree-grants").start();
    }

    /** ACTION_OPEN_DOCUMENT allowing several files; {@code picked} gets their Uris. */
    void openDocuments(String[] mimeTypes, Consumer<List<Uri>> picked) {
        Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        i.addCategory(Intent.CATEGORY_OPENABLE);
        i.setType("*/*");
        if (mimeTypes.length > 0) i.putExtra(Intent.EXTRA_MIME_TYPES, mimeTypes);
        i.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
        intent(i, data -> {
            List<Uri> l = new java.util.ArrayList<>();
            if (data.getClipData() != null) {
                for (int k = 0; k < data.getClipData().getItemCount(); k++) l.add(data.getClipData().getItemAt(k).getUri());
            } else if (data.getData() != null) {
                l.add(data.getData());
            }
            if (!l.isEmpty()) picked.accept(l);
        });
    }

    @SuppressWarnings("deprecation") // startActivityForResult: plain framework Activity, no AndroidX
    private void intent(Intent i, Consumer<Intent> then) {
        pendingIntent = then;
        try {
            startActivityForResult(i, REQ_INTENT);
        } catch (ActivityNotFoundException e) {
            pendingIntent = null;
            Ui.toast(this, "No document picker on this device");
        }
    }

    @Override
    @SuppressWarnings("deprecation")
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQ_CREDENTIAL) {
            Runnable then = pendingCredential;
            pendingCredential = null;
            if (then != null && resultCode == RESULT_OK) then.run();
            else if (then != null) Ui.toast(this, "Not confirmed: nothing changed");
            return;
        }
        if (requestCode == REQ_INTENT) {
            Consumer<Intent> then = pendingIntent;
            pendingIntent = null;
            if (then != null && resultCode == RESULT_OK && data != null) then.accept(data);
            return;
        }
        if (requestCode != REQ_DOCUMENT) return;
        Consumer<Uri> then = pendingPick;
        pendingPick = null;
        if (then != null && resultCode == RESULT_OK && data != null && data.getData() != null) then.accept(data.getData());
    }

    /** Also used by GrantPromptActivity. */
    static TextView text(Context ctx, String s, int sp) {
        return Ui.text(ctx, s, sp);
    }

    /** One screen of the manager. Its view is built once and kept across switches. */
    abstract static class Tab {
        final MainActivity a;
        private View view;

        Tab(MainActivity a) {
            this.a = a;
        }

        final View view() {
            if (view == null) view = build();
            return view;
        }

        abstract View build();

        /** (Re)loads the data from the daemon. */
        abstract void refresh();

        /** Handles Back inside the screen (e.g. leave a detail view); false = not handled. */
        boolean back() {
            return false;
        }

        /** Whether {@code t} is this screen or the sub-screen it shows now. */
        boolean shows(Tab t) {
            return t == this;
        }

        <T> void call(Daemon.Call<T> call, Daemon.Ok<T> ok, Consumer<Exception> failed) {
            a.call(call, ok, failed);
        }

        <T> void call(List<String> caps, int timeoutMs, Daemon.Call<T> call, Daemon.Ok<T> ok, Consumer<Exception> failed) {
            a.call(caps, timeoutMs, call, ok, failed);
        }

        int dp(int v) {
            return Ui.dp(a, v);
        }
    }
}
