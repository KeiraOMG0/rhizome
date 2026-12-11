package dev.rhizome.manager;

import android.text.InputType;
import android.view.View;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

import dev.rhizome.manager.store.StoreException;
import dev.rhizome.manager.store.StoreIndex;
import dev.rhizome.manager.store.StoreRules;
import dev.rhizome.proto.Protocol.ModuleInfo;
import dev.rhizome.proto.Protocol.ModuleList;

/**
 * Module store (docs/STORE.md), like {@code rhizome store}: Browse (search, module detail with
 * versions and changelogs, install), Updates (installed modules with a newer version signed by
 * the same certificate; update one or all) and Repositories (add by URL + key after a
 * fingerprint confirmation, remove). The manager fetches and verifies over HTTPS; installs go
 * through the daemon's apps.install (packages.manage + files.write, dangerous: confirmed, own
 * session). Installing never enables a module: that stays in More › Modules.
 */
final class StoreTab extends MainActivity.Tab {
    private static final int BROWSE = 0, UPDATES = 1, REPOS = 2;
    private static final ExecutorService NET = Executors.newSingleThreadExecutor();
    /** Same text as the Modules screen. */
    static final String ROOT_WARNING = "⚠  This module runs code as root. Its worker can read and change anything on this device.";

    /** A configured repository and what its last fetch gave. */
    private static final class Loaded {
        final StoreInstall.Repo repo;
        final StoreIndex index;
        final String error;

        Loaded(StoreInstall.Repo repo, StoreIndex index, String error) {
            this.repo = repo;
            this.index = index;
            this.error = error;
        }
    }

    private final List<Loaded> loaded = new ArrayList<>();
    private ModuleList modules;
    private String daemonVersion;
    private String daemonError;
    private boolean fetching;
    private int seg = BROWSE;
    private String query = "";
    /** Shown detail: repository URL + package; null = the segment's list. */
    private String detailRepo, detailPkg;
    private int gen;

    private Button[] segs;
    private LinearLayout content;
    private ScrollView scroll;

    StoreTab(MainActivity a) {
        super(a);
    }

    @Override
    View build() {
        LinearLayout root = Ui.vertical(a);
        segs = Ui.segments(root, new String[]{"Browse", "Updates", "Repositories"}, i -> {
            seg = i;
            detailPkg = null;
            render();
        });
        scroll = new ScrollView(a);
        content = Ui.page(a);
        scroll.addView(content);
        root.addView(scroll, new LinearLayout.LayoutParams(Ui.MATCH, 0, 1f));
        return root;
    }

    @Override
    void refresh() {
        view();
        load();
    }

    @Override
    boolean back() {
        if (detailPkg == null) return false;
        detailPkg = null;
        render();
        return true;
    }

    // ---- loading

    private void load() {
        final int g = ++gen;
        fetching = true;
        render();
        List<StoreInstall.Repo> repos = StoreInstall.repos(a);
        NET.execute(() -> {
            List<Loaded> out = new ArrayList<>();
            Exception netFailure = null;
            for (StoreInstall.Repo r : repos) {
                try {
                    out.add(new Loaded(r, StoreInstall.fetchIndex(r.url, r.key), null));
                } catch (StoreException | RuntimeException e) {
                    out.add(new Loaded(r, null, e.getMessage()));
                    if (netFailure == null && NetAccess.connectFailure(e)) netFailure = e;
                }
            }
            Exception fnet = netFailure;
            Daemon.post(() -> {
                if (g != gen || Ui.gone(a)) return;
                loaded.clear();
                loaded.addAll(out);
                fetching = false;
                render();
                // Every repository failed to connect: maybe Android blocks this app's network.
                if (fnet != null && out.stream().allMatch(x -> x.error != null)) NetAccess.handle(a, fnet, this::load, () -> { });
            });
        });
        // Installed modules (versions, signers) and the daemon version, for updates and detail.
        call(Daemon::modules, (h, l) -> {
            modules = l;
            daemonVersion = h.getDaemonVersion();
            daemonError = null;
            render();
        }, e -> {
            modules = null;
            daemonError = Daemon.explain(e);
            render();
        });
    }

    // ---- rendering

    private void render() {
        if (content == null) return;
        Ui.select(segs, seg);
        content.removeAllViews();
        if (detailPkg != null) {
            Loaded l = find(detailRepo);
            StoreIndex.Module m = l == null || l.index == null ? null : l.index.find(detailPkg);
            if (m != null) {
                renderDetail(l, m);
                return;
            }
            detailPkg = null;
        }
        if (seg == REPOS) renderRepos();
        else if (seg == UPDATES) renderUpdates();
        else renderBrowse();
    }

    private Loaded find(String url) {
        for (Loaded l : loaded) if (l.repo.url.equals(url)) return l;
        return null;
    }

    private ModuleInfo installedModule(String pkg) {
        if (modules == null) return null;
        for (ModuleInfo mi : modules.getModulesList()) if (mi.getPackage().equals(pkg)) return mi;
        return null;
    }

    private static StoreRules.Installed installedOf(ModuleInfo mi) {
        List<String> certs = new ArrayList<>();
        if (!mi.getCertSha256().isEmpty()) certs.add(mi.getCertSha256());
        return new StoreRules.Installed(mi.getVersionCode(), mi.getVersionName(), certs);
    }

    private void status(String s, int color) {
        TextView t = color == 0 ? Ui.muted(a, s, 13) : Ui.colored(a, s, 13, color);
        t.setPadding(0, 0, 0, dp(8));
        content.addView(t);
    }

    private void repoErrors() {
        for (Loaded l : loaded) {
            if (l.error != null) status(l.repo.title() + ": " + l.error, Ui.RED);
        }
    }

    private void renderBrowse() {
        if (loaded.isEmpty() && !fetching) {
            content.addView(Ui.text(a, "No repositories yet.", 15));
            status("Add one under Repositories with its URL and public key. A repository is a signed list of Rhizome modules on any HTTPS host.", 0);
            Button go = Ui.button(a, "Add a repository");
            go.setOnClickListener(v -> addRepo());
            content.addView(go, Ui.wrap());
            return;
        }
        EditText search = Ui.input(a, "Search modules");
        search.setText(query);
        search.setSelection(query.length());
        content.addView(search);
        LinearLayout list = Ui.vertical(a);
        content.addView(list);
        Ui.onText(search, s -> {
            query = s;
            fillBrowse(list);
        });
        if (fetching) status("Loading repositories…", 0);
        repoErrors();
        fillBrowse(list);
    }

    private void fillBrowse(LinearLayout list) {
        list.removeAllViews();
        String q = query.trim().toLowerCase(Locale.ROOT);
        int n = 0;
        for (Loaded l : loaded) {
            if (l.index == null) continue;
            for (StoreIndex.Module m : l.index.modules) {
                String hay = (m.pkg + " " + m.name + " " + m.description + " " + m.author).toLowerCase(Locale.ROOT);
                if (!q.isEmpty() && !hay.contains(q)) continue;
                n++;
                list.addView(Ui.divider(a));
                list.addView(moduleRow(l, m));
            }
        }
        if (n == 0 && !fetching) list.addView(Ui.muted(a, q.isEmpty() ? "The repositories list no modules." : "Nothing found.", 14));
    }

    private View moduleRow(Loaded l, StoreIndex.Module m) {
        LinearLayout row = Ui.vertical(a);
        row.setPadding(0, dp(10), 0, dp(10));
        Ui.tappable(row);
        row.setOnClickListener(v -> {
            detailRepo = l.repo.url;
            detailPkg = m.pkg;
            render();
            scroll.scrollTo(0, 0);
        });
        row.addView(Ui.bold(a, m.name, 16));
        StoreIndex.Version latest = StoreRules.latest(m, daemonVersion);
        String sub = m.pkg + (latest == null ? "" : "  ·  " + latest.versionName) + (loaded.size() > 1 ? "  ·  " + l.repo.title() : "");
        row.addView(Ui.muted(a, sub, 12));
        if (!m.description.isEmpty()) row.addView(Ui.text(a, m.description, 13));
        ModuleInfo mi = installedModule(m.pkg);
        if (m.root()) row.addView(Ui.colored(a, "Runs code as root", 12, Ui.AMBER));
        if (mi != null) {
            StoreRules.UpdateCheck c = StoreRules.updateFor(m, installedOf(mi), daemonVersion);
            String s = "Installed " + mi.getVersionName() + (c.state == StoreRules.AVAILABLE ? " · update to " + c.version.versionName : "");
            row.addView(Ui.colored(a, s, 12, c.state == StoreRules.AVAILABLE ? Ui.AMBER : Ui.GREEN));
        }
        return row;
    }

    private void renderDetail(Loaded l, StoreIndex.Module m) {
        Button backBtn = Ui.flat(a, "‹  Store");
        backBtn.setOnClickListener(v -> back());
        content.addView(backBtn, Ui.wrap());
        content.addView(Ui.bold(a, m.name, 20));
        content.addView(Ui.muted(a, m.pkg, 12));
        if (!m.description.isEmpty()) {
            TextView d = Ui.text(a, m.description, 14);
            d.setPadding(0, dp(8), 0, 0);
            content.addView(d);
        }
        if (m.root()) {
            TextView w = Ui.colored(a, ROOT_WARNING, 14, Ui.RED);
            w.setPadding(0, dp(12), 0, 0);
            content.addView(w);
        }
        LinearLayout card = Ui.card(a, null);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP);
        lp.topMargin = dp(12);
        content.addView(card, lp);
        Ui.row(card, "Kind", m.root() ? "root module (has a root worker)" : "normal module");
        if (!m.author.isEmpty()) Ui.row(card, "Author", m.author);
        if (!m.license.isEmpty()) Ui.row(card, "License", m.license);
        if (!m.sourceUrl.isEmpty()) Ui.row(card, "Source", m.sourceUrl);
        Ui.row(card, "Repository", l.repo.title());
        StoreIndex.Version latest = StoreRules.latest(m, daemonVersion);
        if (latest != null) Ui.row(card, "Signer SHA-256", latest.certSha256);

        ModuleInfo mi = installedModule(m.pkg);
        StoreRules.Installed inst = mi == null ? null : installedOf(mi);
        if (mi != null) Ui.row(card, "Installed", mi.getVersionName() + " (" + mi.getVersionCode() + "), " + mi.getState());
        else if (modules == null) Ui.row(card, "Installed", daemonError == null ? "checking…" : "unknown (" + daemonError + ")");
        else Ui.row(card, "Installed", "no");

        if (latest == null) {
            status("Every version needs a newer daemon than " + daemonVersion + ". Update the Rhizome module first.", Ui.AMBER);
        } else {
            String why = null;
            try {
                StoreRules.checkInstall(inst, latest);
            } catch (StoreException e) {
                why = e.getMessage();
            }
            if (why == null) {
                Button b = Ui.secureButton(a, (inst == null ? "Install " : "Update to ") + latest.versionName);
                b.setOnClickListener(v -> confirmInstall(java.util.Collections.singletonList(new Item(l, m, latest)), inst != null));
                content.addView(b, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
                status(inst == null ? "Installed disabled: review and enable it under More › Modules." : "Same signer as the installed version.", 0);
            } else {
                status(why, inst != null && latest.versionCode <= inst.versionCode ? 0 : Ui.AMBER);
            }
        }

        content.addView(Ui.header(a, "Versions"));
        for (StoreIndex.Version v : m.versions) {
            LinearLayout vc = Ui.card(a, v.versionName + " (" + v.versionCode + ")");
            content.addView(vc);
            Ui.row(vc, "Size", Ui.bytes(v.size));
            if (!v.minDaemonVersion.isEmpty()) {
                Ui.row(vc, "Needs daemon", v.minDaemonVersion + (StoreRules.compatible(v, daemonVersion) ? "" : " (newer than this one)"));
            }
            if (latest == null || !v.certSha256.equals(latest.certSha256)) Ui.row(vc, "Signer SHA-256", v.certSha256);
            if (!v.changelog.isEmpty()) vc.addView(Ui.text(a, v.changelog, 13));
            // Like `rhizome store install <pkg> --version-code N`: an older (or not newest) version,
            // under the same rules (same signer, never a downgrade, daemon new enough).
            if (v != latest && StoreRules.compatible(v, daemonVersion) && (mi != null || modules != null)) {
                boolean ok = true;
                try {
                    StoreRules.checkInstall(inst, v);
                } catch (StoreException e) {
                    ok = false;
                }
                if (ok) {
                    Button b = Ui.secureButton(a, (inst == null ? "Install " : "Update to ") + v.versionName);
                    b.setOnClickListener(x -> confirmInstall(java.util.Collections.singletonList(new Item(l, m, v)), inst != null));
                    vc.addView(b, Ui.wrap());
                }
            }
        }
    }

    private void renderUpdates() {
        if (fetching) status("Loading repositories…", 0);
        repoErrors();
        if (modules == null) {
            status(daemonError == null ? "Reading installed modules…" : "Cannot read installed modules: " + daemonError, daemonError == null ? 0 : Ui.RED);
            return;
        }
        List<Item> available = new ArrayList<>();
        int known = 0;
        for (ModuleInfo mi : modules.getModulesList()) {
            Item best = null;
            StoreRules.UpdateCheck blocked = null;
            boolean found = false;
            for (Loaded l : loaded) {
                StoreIndex.Module m = l.index == null ? null : l.index.find(mi.getPackage());
                if (m == null) continue;
                found = true;
                StoreRules.UpdateCheck c = StoreRules.updateFor(m, installedOf(mi), daemonVersion);
                if (c.state == StoreRules.AVAILABLE && (best == null || c.version.versionCode > best.v.versionCode)) best = new Item(l, m, c.version);
                if (c.state == StoreRules.BLOCKED) blocked = c;
            }
            if (!found) continue;
            known++;
            if (best != null) {
                available.add(best);
                Item it = best;
                LinearLayout r = Ui.vertical(a);
                r.setPadding(0, dp(10), 0, dp(10));
                r.addView(Ui.bold(a, it.m.name, 16));
                r.addView(Ui.muted(a, mi.getPackage() + "  ·  " + mi.getVersionName() + " → " + it.v.versionName, 12));
                if (!it.v.changelog.isEmpty()) r.addView(Ui.text(a, it.v.changelog, 13));
                Button b = Ui.secureButton(a, "Update");
                b.setOnClickListener(v -> confirmInstall(java.util.Collections.singletonList(it), true));
                r.addView(b, Ui.wrap());
                content.addView(Ui.divider(a));
                content.addView(r);
            } else if (blocked != null) {
                content.addView(Ui.divider(a));
                LinearLayout r = Ui.vertical(a);
                r.setPadding(0, dp(10), 0, dp(10));
                r.addView(Ui.bold(a, mi.getPackage(), 15));
                r.addView(Ui.colored(a, "Newer " + blocked.version.versionName + " not offered: " + blocked.reason, 12, Ui.AMBER));
                content.addView(r);
            }
        }
        if (available.isEmpty()) {
            status(known == 0 ? "None of the installed modules is listed in your repositories." : "All " + known + " installed module(s) from your repositories are up to date.", 0);
        } else if (available.size() > 1) {
            Button all = Ui.secureButton(a, "Update all (" + available.size() + ")");
            all.setOnClickListener(v -> confirmInstall(available, true));
            content.addView(all, 0, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));
        }
    }

    private void renderRepos() {
        Button add = Ui.button(a, "Add repository");
        add.setOnClickListener(v -> addRepo());
        content.addView(add, Ui.wrap());
        List<StoreInstall.Repo> repos = StoreInstall.repos(a);
        if (repos.isEmpty()) status("No repositories. You need the repository's URL and its public key (64 hex characters) from its maintainer.", 0);
        for (StoreInstall.Repo r : repos) {
            Loaded l = find(r.url);
            LinearLayout c = Ui.card(a, r.title());
            Ui.row(c, "URL", r.url);
            byte[] k = StoreRules.unhex(r.key, 32);
            Ui.row(c, "Fingerprint", k == null ? "invalid key" : StoreRules.fingerprint(k));
            if (l != null && l.index != null) Ui.row(c, "Modules", String.valueOf(l.index.modules.size()) + (l.index.maintainer.isEmpty() ? "" : " · " + l.index.maintainer));
            if (l != null && l.error != null) c.addView(Ui.colored(a, l.error, 13, Ui.RED));
            Button rm = Ui.flat(a, "Remove");
            rm.setTextColor(Ui.RED);
            rm.setOnClickListener(v -> Ui.confirm(a, "Remove repository?", "Remove " + r.title() + "? Installed modules stay installed.", "Remove", false, () -> {
                List<StoreInstall.Repo> now = StoreInstall.repos(a);
                now.removeIf(x -> x.url.equals(r.url));
                StoreInstall.saveRepos(a, now);
                load();
            }));
            c.addView(rm, Ui.wrap());
            content.addView(c);
        }
    }

    // ---- adding a repository (trust on add)

    private void addRepo() {
        Ui.prompt(a, "Add repository", "URL of the repository folder or its index.json (https only).", "https://", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI, input -> {
            String url;
            try {
                url = StoreRules.indexUrl(input);
            } catch (StoreException e) {
                Ui.info(a, "Not added", e.getMessage());
                return;
            }
            for (StoreInstall.Repo r : StoreInstall.repos(a)) {
                if (r.url.equals(url)) {
                    Ui.info(a, "Already added", url);
                    return;
                }
            }
            Ui.prompt(a, "Repository key", "The repository's Ed25519 public key (64 hex characters), from its maintainer.", "",
                    InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS, key -> verifyAndAdd(url, key.trim().toLowerCase(Locale.ROOT)));
        });
    }

    private void verifyAndAdd(String url, String key) {
        byte[] k;
        try {
            k = StoreRules.parseKey(key);
        } catch (StoreException e) {
            Ui.info(a, "Not added", e.getMessage());
            return;
        }
        Ui.Progress p = new Ui.Progress(a, "Checking repository", null);
        p.update("Fetching and verifying " + url + "…", 0, 0);
        NET.execute(() -> {
            StoreIndex ix = null;
            Exception failure = null;
            try {
                ix = StoreInstall.fetchIndex(url, key);
            } catch (StoreException | RuntimeException e) {
                failure = e;
            }
            StoreIndex fix = ix;
            Exception ffail = failure;
            Daemon.post(() -> {
                p.dismiss();
                if (Ui.gone(a)) return;
                if (fix == null) {
                    // Blocked network (ROM per-app switch): offer to allow it, then try again.
                    NetAccess.handle(a, ffail, () -> verifyAndAdd(url, key), () -> Ui.info(a, "Not added", ffail.getMessage()));
                    return;
                }
                String msg = "“" + fix.name + "”" + (fix.maintainer.isEmpty() ? "" : " by " + fix.maintainer) + ", " + fix.modules.size()
                        + " module(s).\n\nKey fingerprint:\n" + StoreRules.fingerprint(k)
                        + "\n\nThe index is signed with this key. Compare the fingerprint with the one the maintainer published: "
                        + "from now on only indexes signed with this key are accepted from " + url + ".";
                Ui.confirm(a, "Trust this repository?", msg, "Trust", true, () -> {
                    List<StoreInstall.Repo> now = StoreInstall.repos(a);
                    now.add(new StoreInstall.Repo(url, key, fix.name));
                    StoreInstall.saveRepos(a, now);
                    seg = BROWSE;
                    load();
                });
            });
        });
    }

    // ---- installing

    private static final class Item {
        final Loaded l;
        final StoreIndex.Module m;
        final StoreIndex.Version v;

        Item(Loaded l, StoreIndex.Module m, StoreIndex.Version v) {
            this.l = l;
            this.m = m;
            this.v = v;
        }
    }

    private void confirmInstall(List<Item> items, boolean update) {
        StringBuilder msg = new StringBuilder();
        boolean root = false;
        for (Item it : items) {
            msg.append(it.m.name).append(" ").append(it.v.versionName).append(" (").append(it.m.pkg).append(")\n");
            root |= it.m.root();
        }
        if (root) msg.append("\n").append(ROOT_WARNING).append("\n");
        msg.append("\nDownloaded from ").append(items.size() == 1 ? items.get(0).l.repo.title() : "your repositories")
                .append(", checked against the signed index, and installed as root without Android's install prompt. ");
        msg.append(update ? "Updates must be signed by the installed version's certificate." : "It is installed disabled: enable it under More › Modules.");
        Ui.confirm(a, update ? (items.size() > 1 ? "Update " + items.size() + " modules?" : "Update module?") : "Install module?", msg,
                update ? "Update" : "Install", true, () -> runInstall(items));
    }

    private void runInstall(List<Item> items) {
        Daemon.Job[] job = new Daemon.Job[1];
        Ui.Progress p = new Ui.Progress(a, items.size() > 1 ? "Updating modules" : "Installing", () -> job[0].cancel());
        p.update("Connecting to the daemon…", 0, 0);
        String[] stage = {""};
        job[0] = a.job(Daemon.caps("packages.manage"), 360_000, c -> {
            Map<String, String> results = new HashMap<>();
            List<String> order = new ArrayList<>();
            for (Item it : items) {
                order.add(it.m.pkg);
                try {
                    StoreInstall.install(a, c, it.l.repo.url, it.m, it.v,
                            s -> Daemon.post(() -> {
                                stage[0] = s;
                                p.update(s, 0, 0);
                            }),
                            pr -> Daemon.post(() -> p.update(stage[0] + "\n" + Ui.bytes(pr[0]) + " of " + Ui.bytes(pr[1]), pr[0], pr[1])),
                            () -> job[0] != null && job[0].cancelled());
                    results.put(it.m.pkg, "installed " + it.v.versionName);
                } catch (Daemon.NotGranted | Daemon.Cancelled e) {
                    throw e; // the same for every item: stop here
                } catch (Exception e) {
                    if (items.size() == 1) throw e;
                    results.put(it.m.pkg, "failed: " + (e instanceof StoreException ? e.getMessage() : Daemon.explain(e)));
                }
            }
            StringBuilder out = new StringBuilder();
            for (String pkg : order) out.append(pkg).append(": ").append(results.get(pkg)).append('\n');
            return out.toString();
        }, (h, r) -> {
            p.dismiss();
            Ui.info(a, items.size() > 1 ? "Updates" : "Done", r.trim()
                    + "\n\nModules are never enabled by the store: review them under More › Modules.");
            load();
        }, e -> {
            p.dismiss();
            if (e instanceof StoreException) Ui.info(a, "Not installed", e.getMessage());
            else Ui.error(a, "Not installed", e);
        });
    }
}
