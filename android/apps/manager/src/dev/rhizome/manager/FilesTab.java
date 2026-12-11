package dev.rhizome.manager;

import android.app.AlertDialog;
import android.net.Uri;
import android.text.InputType;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.EditorInfo;
import android.widget.BaseAdapter;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.Spinner;
import android.widget.TextView;

import java.io.File;
import java.io.FileInputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.Deque;
import java.util.List;
import java.util.Locale;

import dev.rhizome.proto.Protocol.FileList;
import dev.rhizome.proto.Protocol.FileStat;
import dev.rhizome.manager.support.Requests;
import dev.rhizome.proto.Protocol.FsPushRequest;

/**
 * File browser over the daemon, like {@code rhizome fs}: fs.list / fs.stat (path bar, up,
 * sort, hidden files; mode, owner, size, time and SELinux context per entry), download (fs.pull
 * into a document the user creates), upload (a picked document via fs.push, with --force,
 * --mode and -p: a name like a/b/file creates the missing folders), new folder (-p and --mode
 * the same way), rename, delete (recursive for folders, confirmed twice), chmod and chown. The
 * daemon's refusals (protected paths, mount points, ...) are shown verbatim. Writes need
 * files.write (see Daemon.need).
 */
final class FilesTab extends MainActivity.Tab {
    private static final int BY_NAME = 0, BY_SIZE = 1, BY_TIME = 2;

    private String path = "/sdcard";
    private final Deque<String> history = new ArrayDeque<>();
    private final List<FileStat> entries = new ArrayList<>();
    private int sort = BY_NAME;
    private boolean hidden;

    private EditText pathBar;
    private TextView info;
    private Adapter adapter;

    FilesTab(MainActivity a) {
        super(a);
    }

    @Override
    View build() {
        LinearLayout v = Ui.vertical(a);
        v.setPadding(dp(12), 0, dp(12), 0);
        LinearLayout bar = Ui.horizontal(a);
        Button up = Ui.flat(a, "↑ Up");
        up.setOnClickListener(x -> go(parent(path), true));
        bar.addView(up, Ui.wrap());
        pathBar = Ui.input(a, "/absolute/path");
        pathBar.setImeOptions(EditorInfo.IME_ACTION_GO);
        pathBar.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS | InputType.TYPE_TEXT_VARIATION_URI);
        pathBar.setOnEditorActionListener((t, id, ev) -> {
            // A hardware Enter reports key down and key up: act once (the IME's Go has no event).
            if (ev != null && ev.getAction() == android.view.KeyEvent.ACTION_DOWN) return true;
            String p = pathBar.getText().toString().trim();
            if (!p.startsWith("/")) {
                Ui.toast(a, "Paths are absolute, e.g. /data/local/tmp");
                return true;
            }
            go(p, true);
            return true;
        });
        bar.addView(pathBar, Ui.weight(1f));
        v.addView(bar, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));

        LinearLayout tools = Ui.horizontal(a);
        Spinner sp = Ui.spinner(a, new String[]{"Name", "Size", "Modified"}, sort, i -> {
            sort = i;
            apply();
        });
        tools.addView(sp, Ui.weight(1f));
        CheckBox hid = Ui.check(a, "Hidden", false);
        hid.setOnCheckedChangeListener((x, on) -> {
            hidden = on;
            load();
        });
        tools.addView(hid, Ui.wrap());
        Button upload = Ui.flat(a, "Upload");
        upload.setOnClickListener(x -> upload());
        tools.addView(upload, Ui.wrap());
        Button mk = Ui.flat(a, "New folder");
        mk.setOnClickListener(x -> mkdir());
        tools.addView(mk, Ui.wrap());
        v.addView(tools, new LinearLayout.LayoutParams(Ui.MATCH, Ui.WRAP));

        info = Ui.muted(a, "", 12);
        v.addView(info);
        ListView list = new ListView(a);
        adapter = new Adapter();
        list.setAdapter(adapter);
        list.setOnItemClickListener((p, view, pos, id) -> tap(entries.get(pos)));
        list.setOnItemLongClickListener((p, view, pos, id) -> {
            actions(entries.get(pos));
            return true;
        });
        v.addView(list, new LinearLayout.LayoutParams(Ui.MATCH, 0, 1f));
        return v;
    }

    @Override
    void refresh() {
        view();
        load();
    }

    @Override
    boolean back() {
        if (history.isEmpty()) return false;
        path = history.pop();
        load();
        return true;
    }

    static String parent(String p) {
        if (p.equals("/")) return "/";
        int i = p.lastIndexOf('/');
        return i <= 0 ? "/" : p.substring(0, i);
    }

    static String join(String dir, String name) {
        return dir.endsWith("/") ? dir + name : dir + "/" + name;
    }

    private void go(String p, boolean remember) {
        if (p.length() > 1 && p.endsWith("/")) p = p.substring(0, p.length() - 1);
        if (p.equals(path)) {
            load();
            return;
        }
        if (remember) history.push(path);
        path = p;
        load();
    }

    private void load() {
        String p = path;
        pathBar.setText(p);
        info.setText("Listing " + p + "…");
        call(c -> Daemon.fsList(c, p, hidden), (h, l) -> {
            if (!p.equals(path)) return;
            show(l);
        }, e -> {
            if (!p.equals(path)) return;
            entries.clear();
            adapter.notifyDataSetChanged();
            info.setText(Daemon.explain(e));
        });
    }

    private void show(FileList l) {
        entries.clear();
        entries.addAll(l.getEntriesList());
        apply();
        StringBuilder s = new StringBuilder(l.getTotal() + " entries");
        if (!l.getResolvedPath().isEmpty()) s.append(" · → ").append(l.getResolvedPath());
        if (l.getTruncated()) s.append(" · only the first ").append(l.getEntriesCount()).append(" are listed");
        s.append(" · long-press for actions");
        info.setText(s);
    }

    private void apply() {
        Comparator<FileStat> dirsFirst = Comparator.comparing((FileStat f) -> !f.getType().equals("dir"));
        Comparator<FileStat> byName = Comparator.comparing((FileStat f) -> f.getName().toLowerCase(Locale.ROOT));
        switch (sort) {
            case BY_SIZE:
                entries.sort(dirsFirst.thenComparing(Comparator.comparingLong(FileStat::getSize).reversed()).thenComparing(byName));
                break;
            case BY_TIME:
                entries.sort(dirsFirst.thenComparing(Comparator.comparingLong(FileStat::getMtimeMs).reversed()).thenComparing(byName));
                break;
            default:
                entries.sort(dirsFirst.thenComparing(byName));
        }
        adapter.notifyDataSetChanged();
    }

    private void tap(FileStat f) {
        String full = join(path, f.getName());
        if (f.getType().equals("dir")) {
            go(full, true);
        } else if (f.getType().equals("symlink")) {
            // Follow like `ls`: try it as a directory; the daemon says if it is not one.
            call(c -> Daemon.fsStat(c, f.getSymlinkTarget().startsWith("/") ? f.getSymlinkTarget() : join(path, f.getSymlinkTarget())),
                    (h, t) -> {
                        if (t.getType().equals("dir")) go(full, true);
                        else actions(f);
                    }, e -> actions(f));
        } else {
            actions(f);
        }
    }

    // ---- actions

    private void actions(FileStat f) {
        String full = join(path, f.getName());
        List<String> labels = new ArrayList<>();
        List<Runnable> runs = new ArrayList<>();
        labels.add("Details");
        runs.add(() -> details(full));
        if (f.getType().equals("file") || f.getType().equals("symlink")) {
            labels.add("Download");
            runs.add(() -> download(f, full));
        }
        labels.add("Rename / move");
        runs.add(() -> rename(f, full));
        if (f.getType().equals("file") || f.getType().equals("dir")) {
            labels.add("Permissions (chmod)");
            runs.add(() -> chmod(f, full));
        }
        if (f.getType().equals("file") || f.getType().equals("dir")) {
            labels.add("Owner (chown)");
            runs.add(() -> chown(f, full));
        }
        labels.add("Copy path");
        runs.add(() -> Ui.copy(a, full));
        labels.add("Delete");
        runs.add(() -> delete(f, full));
        if (Ui.gone(a)) return;
        new AlertDialog.Builder(a)
                .setTitle(f.getName())
                .setItems(labels.toArray(new String[0]), (d, w) -> runs.get(w).run())
                .show();
    }

    private void details(String full) {
        call(c -> Daemon.fsStat(c, full), (h, s) -> {
            StringBuilder b = new StringBuilder();
            b.append("Path: ").append(s.getPath()).append('\n');
            b.append("Type: ").append(s.getType()).append('\n');
            if (!s.getSymlinkTarget().isEmpty()) b.append("Target: ").append(s.getSymlinkTarget()).append('\n');
            b.append("Size: ").append(Ui.bytes(s.getSize())).append(" (").append(s.getSize()).append(" bytes)\n");
            b.append("Mode: ").append(s.getModeOctal()).append("  ").append(s.getPermissions()).append('\n');
            b.append("Owner: ").append(owner(s)).append('\n');
            b.append("SELinux: ").append(s.getSelinuxContext()).append('\n');
            b.append("Modified: ").append(Ui.time(s.getMtimeMs())).append('\n');
            b.append("Accessed: ").append(Ui.time(s.getAtimeMs())).append('\n');
            b.append("Changed: ").append(Ui.time(s.getCtimeMs())).append('\n');
            b.append("Inode: ").append(s.getInode()).append(" · links ").append(s.getLinks()).append('\n');
            if (s.getType().equals("char") || s.getType().equals("block")) b.append("Device: ").append(s.getRdevMajor()).append(':').append(s.getRdevMinor()).append('\n');
            b.append("Mount: ").append(s.getMountPoint()).append(" (").append(s.getFsType()).append(", ").append(s.getMountSource()).append(')');
            Ui.info(a, s.getName(), b);
        }, e -> Ui.error(a, "Cannot read details", e));
    }

    static String owner(FileStat s) {
        String u = s.getOwner().isEmpty() ? String.valueOf(s.getUid()) : s.getOwner();
        String g = s.getGroup().isEmpty() ? String.valueOf(s.getGid()) : s.getGroup();
        return u + ":" + g;
    }

    private void download(FileStat f, String full) {
        boolean link = f.getType().equals("symlink");
        if (link) {
            Ui.confirm(a, "Download the link's target?", f.getName() + " is a symbolic link to " + f.getSymlinkTarget()
                    + ". Download the file it points to?", "Download", false, () -> pickTarget(f.getName(), full, true));
        } else {
            pickTarget(f.getName(), full, false);
        }
    }

    private void pickTarget(String name, String full, boolean follow) {
        a.createDocument("application/octet-stream", name, uri -> pull(full, follow, uri));
    }

    private void pull(String full, boolean follow, Uri uri) {
        Daemon.Job[] job = new Daemon.Job[1];
        Ui.Progress p = new Ui.Progress(a, "Downloading", () -> job[0].cancel());
        p.update(full, 0, 0);
        long[] total = {-1};
        job[0] = a.job(Daemon.CAPS, 60_000, c -> {
            // The size comes with the metadata; stat first for the progress bar.
            try {
                total[0] = Daemon.fsStat(c, full).getSize();
            } catch (Exception ignored) {
                // progress without a total
            }
            try (OutputStream out = a.getContentResolver().openOutputStream(uri, "wt")) {
                if (out == null) throw new java.io.IOException("cannot open the document");
                return Daemon.fsPull(c, full, follow, out, n -> Daemon.post(() ->
                        p.update(Ui.bytes(n) + (total[0] > 0 ? " of " + Ui.bytes(total[0]) : ""), n, total[0])));
            }
        }, (h, info) -> {
            p.dismiss();
            Ui.toast(a, "Saved " + Ui.bytes(info.getSize()));
        }, e -> {
            p.dismiss();
            Files.deleteQuietly(a, uri);
            Ui.error(a, "Download failed", e);
        });
    }

    private void upload() {
        String dir = path;
        a.openDocument(new String[]{"*/*"}, uri -> {
            String name = Files.displayName(a, uri, "upload.bin");
            LinearLayout extra = Ui.vertical(a);
            CheckBox overwrite = Ui.check(a, "Replace an existing file (keeps its owner, mode and SELinux label)", false);
            extra.addView(overwrite);
            EditText mode = modeInput("Mode, e.g. 0644 (empty = the replaced file's, or 0644)");
            extra.addView(mode);
            Ui.prompt(a, "Upload to " + dir, "File name on the device (a/b/name creates the missing folders):", name, 0, extra, n -> {
                FsPushRequest req;
                try {
                    req = Requests.push(dir, n, 0, overwrite.isChecked(), Requests.optionalMode(mode.getText().toString()));
                } catch (IllegalArgumentException e) {
                    Ui.toast(a, e.getMessage());
                    return;
                }
                push(uri, req);
            });
        });
    }

    /** An optional octal mode field (empty = the daemon's default). */
    private EditText modeInput(String hint) {
        EditText e = Ui.input(a, hint);
        e.setInputType(InputType.TYPE_CLASS_NUMBER);
        return e;
    }

    private void push(Uri uri, FsPushRequest base) {
        String dest = base.getPath();
        Daemon.Job[] job = new Daemon.Job[1];
        Ui.Progress p = new Ui.Progress(a, "Uploading", () -> job[0].cancel());
        p.update("Reading the file…", 0, 0);
        job[0] = a.job(Daemon.caps("files.write"), 120_000, c -> {
            Daemon.need(c, "files.write", "fs.push", "rhizome fs push <file> " + dest + (base.getOverwrite() ? " --force" : ""));
            File f = Files.copyToCache(a, uri, dest.substring(dest.lastIndexOf('/') + 1));
            try (InputStream in = new FileInputStream(f)) {
                long size = f.length();
                FsPushRequest req = base.toBuilder().setSize(size).build();
                return Daemon.fsPush(c, req, in, n -> Daemon.post(() -> p.update(Ui.bytes(n) + " of " + Ui.bytes(size), n, size)));
            } finally {
                if (!f.delete()) f.deleteOnExit();
            }
        }, (h, r) -> {
            p.dismiss();
            Ui.toast(a, "Uploaded " + dest);
            if (!r.getDetail().isEmpty()) Ui.info(a, "Uploaded", r.getDetail());
            load();
        }, e -> {
            p.dismiss();
            Ui.error(a, "Upload failed", e);
        });
    }

    private void mkdir() {
        String dir = path;
        EditText mode = modeInput("Mode, e.g. 0700 (empty = 0755)");
        Ui.prompt(a, "New folder in " + dir, "Name (a/b/c also creates the missing folders, like mkdir -p):", "", 0, mode, n -> {
            dev.rhizome.proto.Protocol.FsMkdirRequest req;
            try {
                req = Requests.mkdir(dir, n, Requests.optionalMode(mode.getText().toString()));
            } catch (IllegalArgumentException e) {
                Ui.toast(a, e.getMessage());
                return;
            }
            write("Folder not created", c -> Daemon.fsMkdir(c, req));
        });
    }

    private void rename(FileStat f, String full) {
        CheckBox overwrite = Ui.check(a, "Replace an existing destination", false);
        Ui.prompt(a, "Rename / move", "New name, or an absolute path on the same filesystem:", f.getName(), 0, overwrite, n -> {
            if (n.isEmpty()) return;
            String to = n.startsWith("/") ? n : join(path, n);
            if (to.equals(full)) return;
            boolean ow = overwrite.isChecked();
            Runnable go = () -> write("Not renamed", c -> Daemon.fsRename(c, full, to, ow));
            if (ow) Ui.confirm(a, "Replace?", "Replace " + to + " if it exists?", "Replace", true, go);
            else go.run();
        });
    }

    private void chmod(FileStat f, String full) {
        Ui.prompt(a, "Permissions of " + f.getName(), "Octal mode, e.g. 0644 or 755 (now " + f.getModeOctal() + " " + f.getPermissions()
                        + "). setuid/setgid are refused.", f.getModeOctal(), InputType.TYPE_CLASS_NUMBER, m -> {
            Integer mode = parseMode(m);
            if (mode == null) {
                Ui.toast(a, "“" + m + "” is not an octal mode like 0644 (setuid/setgid refused)");
                return;
            }
            write("Mode not changed", c -> Daemon.fsChmod(c, full, mode));
        });
    }

    private void chown(FileStat f, String full) {
        Ui.prompt(a, "Owner of " + f.getName(), "user, user:group, :group or user: (now " + owner(f) + "). Each part is a number, "
                        + "an Android name (root, system, shell, media_rw, u0_a123) or a package name; names are resolved on the device. "
                        + "Not recursive; refused on /sdcard and for setuid/setgid files.", owner(f), 0, spec -> {
            dev.rhizome.proto.Protocol.FsChownRequest req;
            try {
                req = Daemon.chownRequest(full, spec);
            } catch (IllegalArgumentException e) {
                Ui.toast(a, e.getMessage());
                return;
            }
            write("Owner not changed", c -> Daemon.fsChown(c, req));
        });
    }

    /** Same rules as the CLI's parse_mode: 1-4 octal digits, no setuid/setgid. */
    static Integer parseMode(String s) {
        return Requests.parseMode(s);
    }

    private void delete(FileStat f, String full) {
        boolean dir = f.getType().equals("dir");
        if (!dir) {
            Ui.confirm(a, "Delete?", "Delete " + full + "?" + (f.getType().equals("symlink") ? "\n(Only the link is removed.)" : "")
                    + "\nThis cannot be undone.", "Delete", true, () -> write("Not deleted", c -> Daemon.fsRemove(c, full, false)));
            return;
        }
        Ui.confirm(a, "Delete folder?", "Delete the folder " + full + "?", "Continue", true, () ->
                Ui.confirm(a, "Delete everything in it?", "This removes " + full + " and EVERYTHING inside it, recursively "
                                + "(never crossing into another mount, at most 100 000 entries). This cannot be undone.",
                        "Delete all", true, () -> write("Not deleted", c -> Daemon.fsRemove(c, full, true))));
    }

    /** Runs a write operation in a session that asks for files.write; reloads on success. */
    private void write(String failTitle, Daemon.Call<dev.rhizome.proto.Protocol.FsWriteResult> op) {
        a.job(Daemon.caps("files.write"), 120_000, op, (h, r) -> {
            String msg = r.getRemoved() > 0 ? "Removed " + r.getRemoved() + " entries" : "Done";
            Ui.toast(a, msg);
            if (!r.getDetail().isEmpty()) Ui.info(a, "Done", r.getDetail());
            load();
        }, e -> Ui.error(a, failTitle, e));
    }

    private final class Adapter extends BaseAdapter {
        @Override
        public int getCount() {
            return entries.size();
        }

        @Override
        public Object getItem(int position) {
            return entries.get(position);
        }

        @Override
        public long getItemId(int position) {
            return position;
        }

        @Override
        public View getView(int position, View convert, ViewGroup parent) {
            LinearLayout row;
            TextView title, sub, ctx;
            if (convert instanceof LinearLayout) {
                row = (LinearLayout) convert;
                title = (TextView) row.getChildAt(0);
                sub = (TextView) row.getChildAt(1);
                ctx = (TextView) row.getChildAt(2);
            } else {
                row = Ui.vertical(a);
                row.setPadding(0, dp(6), 0, dp(6));
                title = Ui.bold(a, "", 15);
                title.setSingleLine(true);
                title.setEllipsize(android.text.TextUtils.TruncateAt.MIDDLE);
                sub = Ui.muted(a, "", 12);
                sub.setTypeface(android.graphics.Typeface.MONOSPACE);
                ctx = Ui.muted(a, "", 11);
                row.addView(title);
                row.addView(sub);
                row.addView(ctx);
            }
            FileStat f = entries.get(position);
            String name = f.getName();
            switch (f.getType()) {
                case "dir": name += "/"; break;
                case "symlink": name += "  →  " + f.getSymlinkTarget(); break;
                default: break;
            }
            title.setText(name);
            if (!f.getError().isEmpty()) {
                sub.setText(f.getError());
                ctx.setText("");
                return row;
            }
            String size = f.getType().equals("dir") ? "" : "  " + Ui.bytes(f.getSize());
            sub.setText(f.getPermissions() + "  " + owner(f) + size + "  " + Ui.time(f.getMtimeMs()));
            ctx.setText(f.getSelinuxContext());
            ctx.setVisibility(f.getSelinuxContext().isEmpty() ? View.GONE : View.VISIBLE);
            return row;
        }
    }
}
