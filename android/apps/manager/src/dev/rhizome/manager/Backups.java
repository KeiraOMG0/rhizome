package dev.rhizome.manager;

import android.content.ContentResolver;
import android.net.Uri;
import android.provider.DocumentsContract;
import android.provider.OpenableColumns;
import android.database.Cursor;
import android.widget.CheckBox;
import android.widget.LinearLayout;
import android.widget.Spinner;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.FilterInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Date;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.function.Consumer;
import java.util.zip.GZIPInputStream;

import dev.rhizome.client.DaemonClient;
import dev.rhizome.proto.Protocol.BackupCreateInfo;
import dev.rhizome.proto.Protocol.BackupCreateRequest;
import dev.rhizome.proto.Protocol.BackupRestoreRequest;
import dev.rhizome.proto.Protocol.BackupRestoreResult;
import dev.rhizome.proto.Protocol.Request;
import dev.rhizome.proto.Protocol.Response;

/**
 * App backup & restore (capability {@code backup}, docs/BACKUP.md). Backups are written into a
 * folder the user picks (ACTION_OPEN_DOCUMENT_TREE); restores read .rzb documents. Every run is
 * confirmed and uses its own session asking for the dangerous {@code backup} capability; the
 * daemon decides (refused: an explanation with the equivalent CLI command to copy).
 */
final class Backups {
    /** Options of a backup run. */
    static final class Options {
        boolean external, obb, cache, noStop;
        /** Android user whose apps are backed up (0 = main user). */
        int user;
    }

    /** One restore: the document and what its manifest says. */
    static final class Picked {
        final Uri uri;
        final String name;
        final long size;
        String pkg = "";
        String summary = "";
        String problem = "";

        Picked(Uri uri, String name, long size) {
            this.uri = uri;
            this.name = name;
            this.size = size;
        }
    }

    private static final ExecutorService BG = Executors.newSingleThreadExecutor();
    private static final int CREATE_TIMEOUT_MS = 600_000;
    private static final int RESTORE_TIMEOUT_MS = 900_000;

    // ---------------------------------------------------------------- backup

    /** Picks a folder, confirms, then backs up {@code pkgs} one after another into it. */
    static void backup(MainActivity a, List<String> pkgs, Options o) {
        if (pkgs.isEmpty()) {
            Ui.toast(a, "Select at least one app");
            return;
        }
        a.openTree(tree -> {
            String what = pkgs.size() == 1 ? Daemon.label(a, pkgs.get(0)) + " (" + pkgs.get(0) + ")" : pkgs.size() + " apps";
            Ui.confirm(a, "Back up " + what + "?",
                    "Each app is " + (o.noStop ? "backed up while it runs (data may be inconsistent)" : "force-stopped first")
                            + ". The backup holds all of the app's data, including logins and tokens: keep the files private.",
                    "Back up", true, () -> run(a, tree, pkgs, o));
        });
    }

    private static String cli(List<String> pkgs, Options o) {
        StringBuilder b = new StringBuilder("rhizome backup");
        for (String p : pkgs) b.append(' ').append(p);
        if (o.external) b.append(" --external");
        if (o.obb) b.append(" --obb");
        if (o.cache) b.append(" --include-cache");
        if (o.noStop) b.append(" --no-stop");
        if (o.user != 0) b.append(" --user ").append(o.user);
        return b.toString();
    }

    private static void run(MainActivity a, Uri tree, List<String> pkgs, Options o) {
        Daemon.Job[] job = new Daemon.Job[1];
        Ui.Progress p = new Ui.Progress(a, "Backing up", () -> job[0].cancel());
        List<String> report = new ArrayList<>();
        job[0] = a.job(Daemon.caps("backup"), CREATE_TIMEOUT_MS, c -> {
            Daemon.need(c, "backup", "backup.create", cli(pkgs, o));
            ContentResolver cr = a.getContentResolver();
            Uri dir = DocumentsContract.buildDocumentUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree));
            int ok = 0;
            for (int i = 0; i < pkgs.size(); i++) {
                if (job[0] != null && job[0].cancelled()) throw new Daemon.Cancelled();
                String pkg = pkgs.get(i);
                String prefix = (pkgs.size() > 1 ? (i + 1) + "/" + pkgs.size() + "  " : "") + pkg;
                Daemon.post(() -> p.update(prefix + ": preparing…", 0, 0));
                String stamp = new SimpleDateFormat("yyyyMMdd-HHmmss", Locale.ROOT).format(new Date());
                Uri doc = DocumentsContract.createDocument(cr, dir, "application/octet-stream", pkg + "-" + stamp + ".rzb");
                if (doc == null) throw new IOException("cannot create a file in the chosen folder");
                try {
                    BackupCreateInfo info;
                    try (OutputStream out = cr.openOutputStream(doc, "wt")) {
                        if (out == null) throw new IOException("cannot open the new file");
                        info = create(c, pkg, o, out, n -> Daemon.post(() -> p.update(prefix + ": " + Ui.bytes(n), 0, 0)));
                    }
                    String line = pkg + ": " + Ui.bytes(info.getEstimatedBytes()) + " of data, parts " + String.join(", ", info.getPartsList());
                    if (!info.getFileName().isEmpty()) {
                        try {
                            Uri renamed = DocumentsContract.renameDocument(cr, doc, info.getFileName());
                            if (renamed != null) doc = renamed;
                        } catch (Exception ignored) {
                            // keep the local name
                        }
                    }
                    for (String w : info.getWarningsList()) line += "\n  warning: " + w;
                    report.add(line);
                    ok++;
                } catch (DaemonClient.DaemonException e) {
                    Files.deleteQuietly(a, doc);
                    if (job[0] != null && job[0].cancelled()) throw new Daemon.Cancelled();
                    if (pkgs.size() == 1) throw e;
                    report.add(pkg + ": FAILED " + Daemon.explain(e));
                } catch (Exception e) {
                    Files.deleteQuietly(a, doc);
                    throw e;
                }
            }
            return ok;
        }, (h, ok) -> {
            p.dismiss();
            Ui.info(a, ok + " of " + pkgs.size() + " backed up", String.join("\n\n", report));
        }, e -> {
            p.dismiss();
            Ui.error(a, "Backup failed", e);
        });
    }

    static BackupCreateInfo create(DaemonClient c, String pkg, Options o, OutputStream out, Consumer<Long> progress) throws Exception {
        BackupCreateRequest req = BackupCreateRequest.newBuilder().setPackage(pkg).setIncludeExternal(o.external).setIncludeObb(o.obb)
                .setIncludeCache(o.cache).setNoStop(o.noStop).setCompressionLevel(3).setUser(o.user).build();
        long[] got = {0};
        Response r = c.callDownload("backup.create", Request.newBuilder().setBackupCreate(req), d -> {
            out.write(d);
            got[0] += d.length;
            progress.accept(got[0]);
        });
        if (r.getResultCase() != Response.ResultCase.BACKUP_CREATE) {
            throw new DaemonClient.DaemonException("TRANSPORT", "backup.create", "unexpected answer from the daemon (" + r.getResultCase() + ")");
        }
        return r.getBackupCreate();
    }

    // ---------------------------------------------------------------- restore

    /** Picks .rzb documents, shows their manifests and the options, confirms, restores. */
    static void restore(MainActivity a) {
        restore(a, 0);
    }

    /** Restores into Android user {@code user} (0 = main user). */
    static void restore(MainActivity a, int user) {
        a.openDocuments(new String[]{"application/octet-stream", "application/gzip", "application/x-gzip", "*/*"}, uris -> {
            Ui.toast(a, "Reading " + uris.size() + " file(s)…");
            BG.execute(() -> {
                List<Picked> l = new ArrayList<>();
                for (Uri u : uris) l.add(readManifest(a, u));
                Daemon.post(() -> {
                    if (!a.isDestroyed()) confirmRestore(a, l, user);
                });
            });
        });
    }

    private static void confirmRestore(MainActivity a, List<Picked> picked, int user) {
        StringBuilder msg = new StringBuilder();
        List<Picked> good = new ArrayList<>();
        for (Picked p : picked) {
            msg.append(p.name).append('\n');
            if (!p.problem.isEmpty()) {
                msg.append("  not a usable backup: ").append(p.problem).append("\n\n");
            } else {
                msg.append(p.summary).append("\n\n");
                good.add(p);
            }
        }
        if (good.isEmpty()) {
            Ui.info(a, "Nothing to restore", msg.toString().trim());
            return;
        }
        msg.append("Restoring replaces the app's current data. The daemon verifies every checksum first and changes nothing if the archive is damaged.");
        LinearLayout opts = Ui.vertical(a);
        Spinner mode = Ui.spinner(a, new String[]{"APKs (if needed) and data", "Data only", "APKs only"}, 0, i -> { });
        opts.addView(mode);
        CheckBox reinstall = Ui.check(a, "Reinstall the APKs even when the app is installed", false);
        CheckBox downgrade = Ui.check(a, "Allow installing an older version", false);
        CheckBox force = Ui.check(a, "Restore even if the installed app has another signer", false);
        opts.addView(reinstall);
        opts.addView(downgrade);
        opts.addView(force);
        if (user != 0) msg.append("\n\nInto Android user ").append(user).append(".");
        Ui.confirm(a, "Restore " + good.size() + " backup(s)?", msg.toString(), opts, "Restore", true, () -> {
            BackupRestoreRequest.Builder base = BackupRestoreRequest.newBuilder().setUser(user)
                    .setDataOnly(mode.getSelectedItemPosition() == 1).setApkOnly(mode.getSelectedItemPosition() == 2)
                    .setReinstall(reinstall.isChecked()).setAllowDowngrade(downgrade.isChecked()).setForce(force.isChecked());
            runRestore(a, good, base);
        });
    }

    private static void runRestore(MainActivity a, List<Picked> l, BackupRestoreRequest.Builder base) {
        Daemon.Job[] job = new Daemon.Job[1];
        Ui.Progress p = new Ui.Progress(a, "Restoring", () -> job[0].cancel());
        List<String> report = new ArrayList<>();
        StringBuilder cli = new StringBuilder("rhizome restore");
        for (Picked x : l) cli.append(" ").append(x.name);
        if (base.getDataOnly()) cli.append(" --data-only");
        if (base.getApkOnly()) cli.append(" --apk-only");
        if (base.getReinstall()) cli.append(" --reinstall");
        if (base.getAllowDowngrade()) cli.append(" --allow-downgrade");
        if (base.getForce()) cli.append(" --force");
        if (base.getUser() != 0) cli.append(" --user ").append(base.getUser());
        cli.append(" --confirm");
        job[0] = a.job(Daemon.caps("backup"), RESTORE_TIMEOUT_MS, c -> {
            Daemon.need(c, "backup", "backup.restore", cli.toString());
            int ok = 0;
            for (int i = 0; i < l.size(); i++) {
                Picked x = l.get(i);
                String prefix = (l.size() > 1 ? (i + 1) + "/" + l.size() + "  " : "") + x.pkg;
                BackupRestoreRequest req = base.clone().setExpectedPackage(x.pkg).build();
                try (InputStream in = a.getContentResolver().openInputStream(x.uri)) {
                    if (in == null) throw new IOException("cannot open " + x.name);
                    InputStream counted = new FilterInputStream(in) {
                        long sent;

                        @Override
                        public int read(byte[] b, int off, int len) throws IOException {
                            int n = super.read(b, off, len);
                            if (n > 0) {
                                sent += n;
                                long s = sent;
                                Daemon.post(() -> p.update(s >= x.size && x.size > 0 ? prefix + ": installing / swapping in…" : prefix + ": " + Ui.bytes(s) + (x.size > 0 ? " of " + Ui.bytes(x.size) : ""), s, x.size));
                            }
                            return n;
                        }
                    };
                    Response r = c.callUpload("backup.restore", Request.newBuilder().setBackupRestore(req), counted);
                    if (r.getResultCase() != Response.ResultCase.BACKUP_RESTORE) {
                        throw new DaemonClient.DaemonException("TRANSPORT", "backup.restore", "unexpected answer from the daemon (" + r.getResultCase() + ")");
                    }
                    BackupRestoreResult res = r.getBackupRestore();
                    String line = res.getPackage() + ": " + (res.getInstalled() ? "installed, " : "")
                            + (res.getRestoredPartsCount() > 0 ? "data restored (" + String.join(", ", res.getRestoredPartsList()) + ", " + res.getEntries() + " entries)" : "no data restored");
                    for (String w : res.getWarningsList()) line += "\n  warning: " + w;
                    report.add(line);
                    ok++;
                } catch (DaemonClient.DaemonException e) {
                    if (job[0] != null && job[0].cancelled()) throw new Daemon.Cancelled();
                    if (l.size() == 1) throw e;
                    report.add(x.pkg + ": FAILED " + Daemon.explain(e));
                }
            }
            return ok;
        }, (h, ok) -> {
            p.dismiss();
            Ui.info(a, ok + " of " + l.size() + " restored", String.join("\n\n", report));
        }, e -> {
            p.dismiss();
            Ui.error(a, "Restore failed", e);
        });
    }

    // ---------------------------------------------------------------- manifest preview

    private static long size(ContentResolver cr, Uri uri) {
        try (Cursor c = cr.query(uri, new String[]{OpenableColumns.SIZE}, null, null, null)) {
            if (c != null && c.moveToFirst() && !c.isNull(0)) return c.getLong(0);
        } catch (RuntimeException ignored) {
            // unknown
        }
        return -1;
    }

    private static void readFully(InputStream in, byte[] b) throws IOException {
        int off = 0;
        while (off < b.length) {
            int n = in.read(b, off, b.length - off);
            if (n < 0) throw new IOException("unexpected end of file");
            off += n;
        }
    }

    private static void skipFully(InputStream in, long n) throws IOException {
        byte[] buf = new byte[8192];
        while (n > 0) {
            int k = in.read(buf, 0, (int) Math.min(buf.length, n));
            if (k < 0) throw new IOException("unexpected end of file");
            n -= k;
        }
    }

    private static long octal(byte[] h, int off, int len) {
        long v = 0;
        for (int i = off; i < off + len; i++) {
            int ch = h[i] & 0xff;
            if (ch == 0 || ch == ' ') {
                if (v > 0) break;
                continue;
            }
            if (ch < '0' || ch > '7') return -1;
            v = v * 8 + (ch - '0');
        }
        return v;
    }

    /**
     * Reads only the manifest (the archive's first member) for the preview; integrity is
     * verified by the daemon during the restore (and by `rhizome backup inspect`).
     */
    static Picked readManifest(android.content.Context ctx, Uri uri) {
        ContentResolver cr = ctx.getContentResolver();
        Picked p = new Picked(uri, Files.displayName(ctx, uri, "backup.rzb"), size(cr, uri));
        try (InputStream raw = cr.openInputStream(uri)) {
            if (raw == null) throw new IOException("cannot open");
            GZIPInputStream in = new GZIPInputStream(raw, 64 * 1024);
            byte[] h = new byte[512];
            for (int k = 0; k < 4; k++) { // at most a few pax headers before the manifest
                readFully(in, h);
                long size = octal(h, 124, 12);
                if (size < 0) throw new IOException("not a Rhizome backup (bad tar header)");
                long padded = (size + 511) / 512 * 512;
                char type = (char) h[156];
                String name = new String(h, 0, 100, StandardCharsets.UTF_8).replace("\0", "");
                if (type == 'x' || type == 'g') {
                    skipFully(in, padded);
                    continue;
                }
                if (!name.equals("rhizome-backup.json") || size > (1 << 20)) throw new IOException("not a Rhizome backup (no manifest first)");
                byte[] js = new byte[(int) size];
                readFully(in, js);
                JSONObject m = new JSONObject(new String(js, StandardCharsets.UTF_8));
                if (!"rhizome-backup".equals(m.optString("format"))) throw new IOException("not a Rhizome backup");
                p.pkg = m.optString("package");
                StringBuilder s = new StringBuilder();
                s.append("  ").append(m.optString("label", p.pkg)).append(" (").append(p.pkg).append(")\n");
                s.append("  version ").append(m.optString("version_name")).append(" (").append(m.optLong("version_code")).append(")\n");
                s.append("  created ").append(Ui.time(m.optLong("created_at_ms"))).append(" on ").append(m.optString("device_model"))
                        .append(", Android ").append(m.optString("android_release")).append('\n');
                JSONArray apks = m.optJSONArray("apks");
                JSONArray parts = m.optJSONArray("parts");
                s.append("  ").append(apks == null ? 0 : apks.length()).append(" APK(s); data: ");
                List<String> names = new ArrayList<>();
                if (parts != null) for (int i = 0; i < parts.length(); i++) names.add(parts.getJSONObject(i).optString("name"));
                s.append(names.isEmpty() ? "none" : String.join(", ", names));
                if (!m.optBoolean("app_stopped", true)) s.append("\n  taken while the app was running");
                if (p.size > 0) s.append("\n  ").append(Ui.bytes(p.size));
                p.summary = s.toString();
                return p;
            }
            throw new IOException("not a Rhizome backup (no manifest)");
        } catch (Exception e) {
            p.problem = e.getMessage() == null ? e.toString() : e.getMessage();
        }
        return p;
    }

    private Backups() {}
}
