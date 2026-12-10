package dev.rhizome.manager;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.net.Uri;

import org.json.JSONArray;
import org.json.JSONObject;

import java.nio.charset.StandardCharsets;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.function.Consumer;

import dev.rhizome.manager.store.Fetch;

/**
 * Update check (docs/UPDATES.md): asks GitHub for the latest Rhizome release, only when the user
 * taps "Check for updates" or has turned on "Check automatically" (off by default; then at most
 * once a day, when the app opens). The manager does the HTTPS request itself (the INTERNET
 * permission it already holds for the store); the daemon stays offline. Nothing is downloaded
 * or installed: it shows the version, the changelog and a link to the release page on GitHub.
 */
final class Updates {
    // The release list (newest first): /releases/latest skips pre-releases, which Rhizome publishes.
    static final String LATEST_URL = "https://api.github.com/repos/KeiraOMG0/rhizome/releases?per_page=5";
    private static final long MAX_BODY = 1 << 20;
    private static final long DAY_MS = 24L * 3600 * 1000;
    private static final String PREFS = "updates";
    static final String KEY_AUTO = "auto_check";
    private static final String KEY_LAST = "last_check_ms";
    private static final String KEY_NOTIFIED = "notified_tag";
    private static final ExecutorService BG = Executors.newSingleThreadExecutor();

    private Updates() {}

    /** The latest release as GitHub describes it (the fields used). */
    static final class Release {
        String tag = "", name = "", url = "", body = "", published = "";
        boolean newer;
        boolean comparable;
    }

    static SharedPreferences prefs(Context c) {
        return c.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    static boolean auto(Context c) {
        return prefs(c).getBoolean(KEY_AUTO, false);
    }

    static void setAuto(Context c, boolean on) {
        prefs(c).edit().putBoolean(KEY_AUTO, on).apply();
    }

    static long lastCheck(Context c) {
        return prefs(c).getLong(KEY_LAST, 0);
    }

    /** {@code v1.2.3} / {@code 1.2.3-rc1} -> {major, minor, patch, 0 = pre-release / 1 = release}; null if not a version. */
    static long[] parseVersion(String s) {
        if (s == null) return null;
        s = s.trim();
        if (s.startsWith("v") || s.startsWith("V")) s = s.substring(1);
        long release = 1;
        int cut = s.length();
        for (int i = 0; i < s.length(); i++) {
            char ch = s.charAt(i);
            if (ch == '-' || ch == '+') {
                cut = i;
                if (ch == '-' && i + 1 < s.length()) release = 0;
                break;
            }
        }
        String[] p = s.substring(0, cut).split("\\.", -1);
        if (p.length == 0 || p.length > 3) return null;
        long[] v = {0, 0, 0, release};
        try {
            for (int i = 0; i < p.length; i++) {
                if (p[i].isEmpty()) return null;
                v[i] = Long.parseLong(p[i]);
                if (v[i] < 0) return null;
            }
        } catch (NumberFormatException e) {
            return null;
        }
        return v;
    }

    /** 1 = latest is newer, 0 = not newer, -1 = cannot compare. */
    static int newer(String latest, String current) {
        long[] l = parseVersion(latest), c = parseVersion(current);
        if (l == null || c == null) return -1;
        for (int i = 0; i < 4; i++) {
            if (l[i] != c[i]) return l[i] > c[i] ? 1 : 0;
        }
        return 0;
    }

    static Release parse(byte[] json, String current) throws Exception {
        String text = new String(json, StandardCharsets.UTF_8).trim();
        JSONObject o = null;
        if (text.startsWith("[")) {
            JSONArray list = new JSONArray(text);
            for (int i = 0; i < list.length() && o == null; i++) {
                JSONObject r = list.optJSONObject(i);
                if (r != null && !r.optBoolean("draft", false)) o = r;
            }
            if (o == null) throw new Exception("no published release");
        } else {
            o = new JSONObject(text);
        }
        Release r = new Release();
        r.tag = o.optString("tag_name", "");
        if (r.tag.isEmpty()) throw new Exception("not a GitHub release (no tag_name)");
        r.name = o.optString("name", "");
        r.url = o.optString("html_url", "");
        if (!r.url.startsWith("https://github.com/")) r.url = "";
        r.body = o.optString("body", "");
        if (r.body.length() > 8000) r.body = r.body.substring(0, 8000) + "\n…";
        r.published = o.optString("published_at", "");
        JSONArray assets = o.optJSONArray("assets");
        if (assets != null && assets.length() > 0) {
            StringBuilder b = new StringBuilder();
            for (int i = 0; i < assets.length(); i++) {
                JSONObject x = assets.optJSONObject(i);
                if (x != null) b.append("\n• ").append(x.optString("name", ""));
            }
            r.body = r.body + "\n\nFiles:" + b;
        }
        int n = newer(r.tag, current);
        r.comparable = n >= 0;
        r.newer = n == 1;
        return r;
    }

    /** Fetches the latest release off the main thread; the callbacks run on the main thread. */
    static void check(Context ctx, Consumer<Release> ok, Consumer<Exception> failed) {
        Context app = ctx.getApplicationContext();
        BG.execute(() -> {
            try {
                Release r = parse(Fetch.get(LATEST_URL, MAX_BODY), Daemon.VERSION);
                prefs(app).edit().putLong(KEY_LAST, System.currentTimeMillis()).apply();
                Daemon.post(() -> ok.accept(r));
            } catch (Exception e) {
                Daemon.post(() -> failed.accept(e));
            }
        });
    }

    /** When the app opens: only if the user opted in, at most once a day, quiet unless newer. */
    static void autoCheck(Activity a) {
        if (!auto(a) || System.currentTimeMillis() - lastCheck(a) < DAY_MS) return;
        check(a, r -> {
            if (!r.newer || Ui.gone(a)) return;
            if (r.tag.equals(prefs(a).getString(KEY_NOTIFIED, ""))) return; // told once per version
            prefs(a).edit().putString(KEY_NOTIFIED, r.tag).apply();
            show(a, r);
        }, e -> { });
    }

    /** The result dialog: version, changelog, and "Open release page" (GitHub only). */
    static void show(Activity a, Release r) {
        String title = r.newer ? "Rhizome " + r.tag + " is available" : "Rhizome is up to date";
        StringBuilder msg = new StringBuilder();
        msg.append("This manager: ").append(Daemon.VERSION).append("\nLatest release: ").append(r.tag);
        if (!r.published.isEmpty()) msg.append(" (").append(r.published, 0, Math.min(10, r.published.length())).append(")");
        if (!r.comparable) msg.append("\n(The versions cannot be compared.)");
        if (r.newer) {
            msg.append("\n\nUpdate the module in your root manager and install the new manager APK over this one. "
                    + "Check the files against SHA256SUMS.txt from the same release.");
            if (!r.body.trim().isEmpty()) msg.append("\n\n").append(r.body.trim());
        }
        if (r.url.isEmpty()) {
            Ui.info(a, title, msg.toString());
            return;
        }
        Ui.confirm(a, title, msg.toString(), "Open release page", false, () -> {
            try {
                a.startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(r.url)));
            } catch (Exception e) {
                Ui.copy(a, r.url);
            }
        });
    }
}
