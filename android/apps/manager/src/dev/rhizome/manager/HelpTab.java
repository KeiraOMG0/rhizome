package dev.rhizome.manager;

import android.view.View;
import android.widget.LinearLayout;
import android.widget.ScrollView;

/**
 * More › Setup &amp; bug report: the setup diagnosis (also when everything works), the module zip
 * (bundled copy, root manager hand-over, GitHub releases) and Share bug report
 * (docs/ONBOARDING.md).
 */
final class HelpTab extends MainActivity.Tab {
    private LinearLayout content;

    HelpTab(MainActivity a) {
        super(a);
    }

    @Override
    View build() {
        ScrollView scroll = new ScrollView(a);
        content = Ui.page(a);
        content.addView(Ui.muted(a, "Checking the daemon…", 14));
        scroll.addView(content);
        return scroll;
    }

    @Override
    void refresh() {
        view();
        call(c -> Boolean.TRUE, (h, ok) -> render(Setup.diagnose(a, h, null)), e -> render(Setup.diagnose(a, null, e)));
    }

    private void render(Setup.Diagnosis d) {
        content.removeAllViews();
        Setup.render(a, content, d, this::refresh);
    }
}
