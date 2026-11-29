package dev.rhizome.manager;

import android.view.View;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.LinearLayout;

/**
 * A tab that hosts sub-screens: either a scrolling segment bar on top (Device) or a menu that
 * opens one screen at a time (More). Only the shown sub-screen loads data or polls.
 */
abstract class HostTab extends MainActivity.Tab {
    private final String[] names;
    private final boolean menu;
    MainActivity.Tab[] kids;
    /** Shown sub-screen; -1 = the menu (menu hosts only). */
    int cur = -1;
    private FrameLayout frame;
    private Button[] segs;
    /** "‹ More · Screen" above a sub-screen of a menu host. */
    private Button up;

    HostTab(MainActivity a, String[] names, boolean menu) {
        super(a);
        this.names = names;
        this.menu = menu;
    }

    abstract MainActivity.Tab[] children();

    /** The menu (menu hosts only). */
    View menuView() {
        return null;
    }

    @Override
    View build() {
        kids = children();
        LinearLayout root = Ui.vertical(a);
        if (!menu) segs = Ui.segments(root, names, this::open);
        if (menu) {
            up = Ui.flat(a, "");
            up.setOnClickListener(v -> back());
            root.addView(up, Ui.wrap());
        }
        frame = new FrameLayout(a);
        root.addView(frame, new LinearLayout.LayoutParams(Ui.MATCH, 0, 1f));
        if (menu) {
            showMenu();
        } else {
            show(0);
        }
        return root;
    }

    @Override
    boolean shows(MainActivity.Tab t) {
        return t == this || (cur >= 0 && kids[cur].shows(t));
    }

    @Override
    void refresh() {
        view();
        if (cur >= 0) kids[cur].refresh();
        else onMenuRefresh();
    }

    void onMenuRefresh() {}

    /** Shows sub-screen {@code i} and loads it. */
    void open(int i) {
        view();
        if (i == cur) {
            kids[i].refresh();
            return;
        }
        a.invalidate();
        show(i);
        kids[i].refresh();
    }

    private void show(int i) {
        cur = i;
        frame.removeAllViews();
        frame.addView(kids[i].view(), new FrameLayout.LayoutParams(Ui.MATCH, Ui.MATCH));
        if (segs != null) Ui.select(segs, i);
        if (up != null) {
            up.setText("‹  More  ·  " + names[i]);
            up.setVisibility(View.VISIBLE);
        }
    }

    private void showMenu() {
        cur = -1;
        if (up != null) up.setVisibility(View.GONE);
        frame.removeAllViews();
        frame.addView(menuView(), new FrameLayout.LayoutParams(Ui.MATCH, Ui.MATCH));
    }

    @Override
    boolean back() {
        if (cur >= 0 && kids[cur].back()) return true;
        if (menu && cur >= 0) {
            a.invalidate();
            showMenu();
            onMenuRefresh();
            return true;
        }
        if (!menu && cur > 0) {
            open(0);
            return true;
        }
        return false;
    }
}
