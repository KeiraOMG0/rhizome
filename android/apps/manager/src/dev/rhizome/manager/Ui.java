package dev.rhizome.manager;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.DialogInterface;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.text.InputType;
import android.text.TextWatcher;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.AdapterView;
import android.widget.ArrayAdapter;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.ScrollView;
import android.widget.Spinner;
import android.widget.TextView;
import android.widget.Toast;

import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.Locale;
import java.util.function.Consumer;
import java.util.function.IntConsumer;

import dev.rhizome.proto.Protocol.HelloResponse;

/** Small view helpers: the UI is built in code with framework widgets only. */
final class Ui {
    static final int RED = Color.rgb(0xd3, 0x2f, 0x2f);
    static final int GREEN = Color.rgb(0x2e, 0x9d, 0x4f);
    static final int AMBER = Color.rgb(0xe0, 0x8a, 0x00);
    static final int MATCH = LinearLayout.LayoutParams.MATCH_PARENT;
    static final int WRAP = LinearLayout.LayoutParams.WRAP_CONTENT;

    static int dp(Context ctx, int v) {
        return Math.round(v * ctx.getResources().getDisplayMetrics().density);
    }

    static TextView text(Context ctx, String s, int sp) {
        TextView t = new TextView(ctx);
        t.setText(s);
        t.setTextSize(TypedValue.COMPLEX_UNIT_SP, sp);
        return t;
    }

    static TextView bold(Context ctx, String s, int sp) {
        TextView t = text(ctx, s, sp);
        t.setTypeface(Typeface.DEFAULT_BOLD);
        return t;
    }

    /** Secondary text (theme colour, faded: works in light and dark). */
    static TextView muted(Context ctx, String s, int sp) {
        TextView t = text(ctx, s, sp);
        t.setAlpha(0.7f);
        return t;
    }

    static TextView colored(Context ctx, String s, int sp, int color) {
        TextView t = text(ctx, s, sp);
        t.setTextColor(color);
        return t;
    }

    static TextView mono(Context ctx, String s, int sp) {
        TextView t = text(ctx, s, sp);
        t.setTypeface(Typeface.MONOSPACE);
        t.setTextIsSelectable(true);
        return t;
    }

    static TextView header(Context ctx, String s) {
        TextView t = bold(ctx, s, 18);
        t.setPadding(0, dp(ctx, 20), 0, dp(ctx, 4));
        return t;
    }

    static Button button(Context ctx, String label) {
        Button b = new Button(ctx);
        b.setText(label);
        return b;
    }

    /** A button that grants, enables or decides something: ignores taps under an overlay. */
    static Button secureButton(Context ctx, String label) {
        Button b = button(ctx, label);
        b.setFilterTouchesWhenObscured(true);
        return b;
    }

    static Button flat(Context ctx, String label) {
        Button b = new Button(ctx, null, 0, android.R.style.Widget_DeviceDefault_Button_Borderless);
        b.setText(label);
        b.setAllCaps(false);
        return b;
    }

    /** Marks one of a group of flat buttons as selected (bold, opaque). */
    static void select(Button[] group, int idx) {
        for (int i = 0; i < group.length; i++) {
            if (group[i] == null) continue;
            group[i].setTypeface(i == idx ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
            group[i].setAlpha(i == idx ? 1f : 0.6f);
        }
    }

    static View divider(Context ctx) {
        View v = new View(ctx);
        v.setBackgroundColor(0x33888888);
        v.setLayoutParams(new LinearLayout.LayoutParams(MATCH, Math.max(1, dp(ctx, 1) / 2)));
        return v;
    }

    /** Ripple feedback for a tappable row. */
    static void tappable(View v) {
        TypedValue tv = new TypedValue();
        if (v.getContext().getTheme().resolveAttribute(android.R.attr.selectableItemBackground, tv, true)) {
            v.setBackgroundResource(tv.resourceId);
        }
        v.setClickable(true);
        v.setFocusable(true);
    }

    static LinearLayout vertical(Context ctx) {
        LinearLayout l = new LinearLayout(ctx);
        l.setOrientation(LinearLayout.VERTICAL);
        return l;
    }

    static LinearLayout horizontal(Context ctx) {
        LinearLayout l = new LinearLayout(ctx);
        l.setOrientation(LinearLayout.HORIZONTAL);
        l.setGravity(Gravity.CENTER_VERTICAL);
        return l;
    }

    /** Vertical page content with the standard padding. */
    static LinearLayout page(Context ctx) {
        LinearLayout l = vertical(ctx);
        int p = dp(ctx, 16);
        l.setPadding(p, p, p, p);
        return l;
    }

    /** A scrolling page: returns the content; add the scroll view (its parent) to the screen. */
    static LinearLayout scrollPage(Context ctx, ViewGroup holder) {
        ScrollView s = new ScrollView(ctx);
        LinearLayout content = page(ctx);
        s.addView(content);
        holder.addView(s, new LinearLayout.LayoutParams(MATCH, 0, 1f));
        return content;
    }

    /** A bordered card (rounded outline, readable in light and dark). */
    static LinearLayout card(Context ctx, String title) {
        LinearLayout c = vertical(ctx);
        int p = dp(ctx, 12);
        c.setPadding(p, p, p, p);
        GradientDrawable bg = new GradientDrawable();
        bg.setCornerRadius(dp(ctx, 10));
        bg.setStroke(Math.max(1, dp(ctx, 1)), 0x44888888);
        c.setBackground(bg);
        if (title != null) c.addView(bold(ctx, title, 17));
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(MATCH, WRAP);
        lp.bottomMargin = dp(ctx, 12);
        c.setLayoutParams(lp);
        return c;
    }

    /** "key   value" with a fixed key column; the value is selectable. */
    static void row(LinearLayout parent, String key, String value) {
        Context ctx = parent.getContext();
        LinearLayout r = new LinearLayout(ctx);
        r.setPadding(0, dp(ctx, 3), 0, 0);
        r.addView(muted(ctx, key, 14), new LinearLayout.LayoutParams(dp(ctx, 120), WRAP));
        TextView v = text(ctx, value == null || value.isEmpty() ? "?" : value, 14);
        v.setTextIsSelectable(true);
        r.addView(v, weight(1f));
        parent.addView(r);
    }

    /** A horizontally scrolling bar of flat buttons (segments on narrow phones). */
    static Button[] segments(LinearLayout parent, String[] names, IntConsumer onPick) {
        Context ctx = parent.getContext();
        HorizontalScrollView hs = new HorizontalScrollView(ctx);
        hs.setHorizontalScrollBarEnabled(false);
        LinearLayout bar = horizontal(ctx);
        bar.setPadding(dp(ctx, 4), 0, dp(ctx, 4), 0);
        Button[] out = new Button[names.length];
        for (int i = 0; i < names.length; i++) {
            final int idx = i;
            Button b = flat(ctx, names[i]);
            b.setOnClickListener(v -> onPick.accept(idx));
            bar.addView(b, wrap());
            out[i] = b;
        }
        hs.addView(bar);
        parent.addView(hs, new LinearLayout.LayoutParams(MATCH, WRAP));
        parent.addView(divider(ctx));
        return out;
    }

    static EditText input(Context ctx, String hint) {
        EditText e = new EditText(ctx);
        e.setHint(hint);
        e.setSingleLine(true);
        e.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        return e;
    }

    /** Calls {@code onChange} with the text after every edit. */
    static void onText(EditText e, Consumer<String> onChange) {
        e.addTextChangedListener(new TextWatcher() {
            @Override
            public void beforeTextChanged(CharSequence s, int start, int count, int after) {}

            @Override
            public void onTextChanged(CharSequence s, int start, int before, int count) {}

            @Override
            public void afterTextChanged(android.text.Editable s) {
                onChange.accept(s.toString());
            }
        });
    }

    /** A spinner; {@code onPick} runs on user changes only (not for the initial selection). */
    static Spinner spinner(Context ctx, String[] items, int selected, IntConsumer onPick) {
        Spinner s = new Spinner(ctx);
        ArrayAdapter<String> ad = new ArrayAdapter<>(ctx, android.R.layout.simple_spinner_item, items);
        ad.setDropDownViewResource(android.R.layout.simple_spinner_dropdown_item);
        s.setAdapter(ad);
        s.setSelection(selected, false);
        final int[] last = {selected};
        s.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener() {
            @Override
            public void onItemSelected(AdapterView<?> parent, View view, int position, long id) {
                if (position == last[0]) return;
                last[0] = position;
                onPick.accept(position);
            }

            @Override
            public void onNothingSelected(AdapterView<?> parent) {}
        });
        return s;
    }

    static boolean gone(Activity a) {
        return a.isFinishing() || a.isDestroyed();
    }

    /**
     * Confirmation for a destructive action. The confirm button ignores taps under an overlay
     * and, for dangerous actions, is enabled only after a second (no accidental double tap).
     */
    static AlertDialog confirm(Activity a, String title, CharSequence message, String okLabel, boolean dangerous, Runnable ok) {
        return confirm(a, title, message, null, okLabel, dangerous, ok);
    }

    static AlertDialog confirm(Activity a, String title, CharSequence message, View extra, String okLabel, boolean dangerous, Runnable ok) {
        if (gone(a)) return null;
        AlertDialog.Builder b = new AlertDialog.Builder(a)
                .setTitle(title)
                .setMessage(message)
                .setNegativeButton("Cancel", null)
                .setPositiveButton(okLabel, (d, w) -> ok.run());
        if (extra != null) {
            LinearLayout box = vertical(a);
            int p = dp(a, 20);
            box.setPadding(p, 0, p, 0);
            box.addView(extra);
            b.setView(box);
        }
        AlertDialog d = b.create();
        d.setOnShowListener(x -> {
            Button okBtn = d.getButton(DialogInterface.BUTTON_POSITIVE);
            okBtn.setFilterTouchesWhenObscured(true);
            if (dangerous) {
                okBtn.setTextColor(RED);
                okBtn.setEnabled(false);
                okBtn.postDelayed(() -> okBtn.setEnabled(true), 1000);
            }
        });
        d.show();
        return d;
    }

    /** One-line text input dialog. */
    static void prompt(Activity a, String title, String message, String initial, int inputType, Consumer<String> ok) {
        prompt(a, title, message, initial, inputType, null, ok);
    }

    static void prompt(Activity a, String title, String message, String initial, int inputType, View extra, Consumer<String> ok) {
        if (gone(a)) return;
        LinearLayout box = vertical(a);
        int p = dp(a, 20);
        box.setPadding(p, dp(a, 8), p, 0);
        EditText e = input(a, "");
        e.setText(initial);
        e.setInputType(inputType == 0 ? InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS : inputType);
        e.setSelectAllOnFocus(true);
        box.addView(e);
        if (extra != null) box.addView(extra);
        new AlertDialog.Builder(a)
                .setTitle(title)
                .setMessage(message)
                .setView(box)
                .setNegativeButton("Cancel", null)
                .setPositiveButton("OK", (d, w) -> ok.accept(e.getText().toString().trim()))
                .show();
    }

    static CheckBox check(Context ctx, String label, boolean on) {
        CheckBox cb = new CheckBox(ctx);
        cb.setText(label);
        cb.setChecked(on);
        return cb;
    }

    static void info(Activity a, String title, CharSequence message) {
        if (gone(a)) return;
        TextView t = text(a, message.toString(), 14);
        t.setTextIsSelectable(true);
        int p = dp(a, 20);
        t.setPadding(p, dp(a, 8), p, 0);
        ScrollView s = new ScrollView(a);
        s.addView(t);
        new AlertDialog.Builder(a).setTitle(title).setView(s).setPositiveButton("OK", null).show();
    }

    /**
     * Explains a failure. For a dangerous capability the daemon did not give the manager, offers
     * to open More › Advanced mode and to copy the CLI command that does the same from a computer.
     */
    static void error(Activity a, String title, Exception e) {
        if (gone(a) || e instanceof Daemon.Cancelled) {
            if (e instanceof Daemon.Cancelled) toast(a, "Cancelled");
            return;
        }
        AlertDialog.Builder b = new AlertDialog.Builder(a).setTitle(title).setMessage(Daemon.explain(e)).setPositiveButton("OK", null);
        if (e instanceof Daemon.NotGranted) {
            Daemon.NotGranted n = (Daemon.NotGranted) e;
            if (!n.cli.isEmpty()) b.setNeutralButton("Copy command", (d, w) -> copy(a, n.cli));
            if (n.detected && Daemon.dangerous(n.capability) && a instanceof MainActivity) {
                b.setNegativeButton("Turn on advanced mode", (d, w) -> ((MainActivity) a).openMore(MoreTab.ADVANCED));
            }
        }
        b.show();
    }

    static void copy(Context ctx, String s) {
        ClipboardManager cm = (ClipboardManager) ctx.getSystemService(Context.CLIPBOARD_SERVICE);
        if (cm != null) cm.setPrimaryClip(ClipData.newPlainText("rhizome", s));
        toast(ctx, "Copied");
    }

    static void toast(Context ctx, String s) {
        Toast.makeText(ctx, s, Toast.LENGTH_SHORT).show();
    }

    /** A modal progress dialog with a Cancel button (cancelling closes the job's connection). */
    static final class Progress {
        private final AlertDialog dialog;
        private final TextView msg;
        private final ProgressBar bar;

        Progress(Activity a, String title, Runnable cancel) {
            LinearLayout box = vertical(a);
            int p = dp(a, 20);
            box.setPadding(p, dp(a, 12), p, 0);
            msg = text(a, "Starting…", 14);
            box.addView(msg);
            bar = new ProgressBar(a, null, android.R.attr.progressBarStyleHorizontal);
            bar.setIndeterminate(true);
            bar.setMax(1000);
            box.addView(bar, new LinearLayout.LayoutParams(MATCH, WRAP));
            AlertDialog.Builder b = new AlertDialog.Builder(a).setTitle(title).setView(box).setCancelable(false);
            if (cancel != null) b.setNegativeButton("Cancel", (d, w) -> cancel.run());
            dialog = b.create();
            if (!gone(a)) dialog.show();
        }

        void update(String text, long done, long total) {
            msg.setText(text);
            if (total > 0) {
                bar.setIndeterminate(false);
                bar.setProgress((int) Math.min(1000, done * 1000 / total));
            } else {
                bar.setIndeterminate(true);
            }
        }

        void dismiss() {
            if (dialog.isShowing()) {
                try {
                    dialog.dismiss();
                } catch (RuntimeException ignored) {
                    // window already gone
                }
            }
        }
    }

    static LinearLayout.LayoutParams wrap() {
        return new LinearLayout.LayoutParams(WRAP, WRAP);
    }

    static LinearLayout.LayoutParams weight(float w) {
        return new LinearLayout.LayoutParams(0, WRAP, w);
    }

    static String provider(HelloResponse h) {
        switch (h.getRootProvider()) {
            case ROOT_PROVIDER_KERNELSU:
                return "KernelSU";
            case ROOT_PROVIDER_MAGISK:
                return "Magisk";
            case ROOT_PROVIDER_APATCH:
                return "APatch";
            case ROOT_PROVIDER_NONE:
                return "none";
            default:
                return "unknown";
        }
    }

    static String selinux(HelloResponse h) {
        switch (h.getSelinux()) {
            case SELINUX_MODE_ENFORCING:
                return "enforcing";
            case SELINUX_MODE_PERMISSIVE:
                return "permissive";
            case SELINUX_MODE_DISABLED:
                return "disabled";
            default:
                return "unknown";
        }
    }

    static String bytes(long b) {
        if (b < 1024) return b + " B";
        if (b < 1024 * 1024) return String.format(Locale.US, "%.1f KB", b / 1024.0);
        if (b < 1024L * 1024 * 1024) return String.format(Locale.US, "%.1f MB", b / (1024.0 * 1024.0));
        return String.format(Locale.US, "%.2f GB", b / (1024.0 * 1024.0 * 1024.0));
    }

    static String kb(long k) {
        if (k >= 1024L * 1024) return String.format(Locale.US, "%.1f GB", k / (1024.0 * 1024.0));
        if (k >= 1024) return String.format(Locale.US, "%.0f MB", k / 1024.0);
        return k + " KB";
    }

    static String time(long ms) {
        if (ms <= 0) return "?";
        return new SimpleDateFormat("yyyy-MM-dd HH:mm:ss", Locale.US).format(new Date(ms));
    }

    private Ui() {}
}
