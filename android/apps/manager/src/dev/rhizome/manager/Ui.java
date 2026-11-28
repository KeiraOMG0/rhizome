package dev.rhizome.manager;

import android.content.Context;
import android.graphics.Color;
import android.graphics.Typeface;
import android.util.TypedValue;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.TextView;

import java.util.Locale;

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

    /** Vertical page content with the standard padding. */
    static LinearLayout page(Context ctx) {
        LinearLayout l = vertical(ctx);
        int p = dp(ctx, 16);
        l.setPadding(p, p, p, p);
        return l;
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
        return String.format(Locale.US, "%.1f MB", b / (1024.0 * 1024.0));
    }

    private Ui() {}
}
