package dev.rhizome.manager;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Typeface;
import android.text.InputType;
import android.view.KeyEvent;
import android.view.View;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;
import android.widget.Button;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.TextView;

import java.nio.charset.StandardCharsets;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

import dev.rhizome.client.TerminalStream;
import dev.rhizome.manager.term.VtScreen;
import dev.rhizome.proto.Protocol.TerminalOpenInfo;

/**
 * More > Terminal (advanced tier, docs/TERMINAL.md): a shell (uid 2000) or root shell on the
 * device, drawn by {@link VtScreen}. The daemon only offers it when its config enables the
 * terminal, and gives it to the manager only when manager advanced mode lists {@code terminal}
 * / {@code terminal.root} by name; otherwise "Connect" ends in the refusal with "Copy command"
 * ({@code rhizome shell}) and "Turn on advanced mode".
 *
 * Threads: the session runs as a cancellable job (reads output); input is written on a single
 * background thread; the screen is fed and drawn on the UI thread only.
 */
final class TerminalTab extends MainActivity.Tab {
    private static final int SCROLLBACK = 2000;

    private final ExecutorService writer = Executors.newSingleThreadExecutor();
    private boolean root;
    private TermView term;
    private TextView banner, status;
    private Button connect, ctrlKey;
    private Button[] mode;
    private volatile TerminalStream stream;
    private Daemon.Job job;
    private boolean ctrl;

    TerminalTab(MainActivity a) {
        super(a);
    }

    @Override
    View build() {
        LinearLayout root = Ui.vertical(a);
        LinearLayout bar = Ui.horizontal(a);
        bar.setPadding(dp(8), dp(4), dp(8), dp(4));
        mode = new Button[]{Ui.flat(a, "Shell"), Ui.flat(a, "Root")};
        for (int i = 0; i < mode.length; i++) {
            final boolean r = i == 1;
            mode[i].setOnClickListener(v -> pick(r));
            bar.addView(mode[i], Ui.wrap());
        }
        // A plain View measured with WRAP_CONTENT takes all the height it is offered, which made
        // the bar fill the screen and left the terminal 0 px high: the spacer gets a fixed height.
        bar.addView(new View(a), new LinearLayout.LayoutParams(0, 0, 1f));
        connect = Ui.button(a, "Connect");
        connect.setOnClickListener(v -> toggle());
        bar.addView(connect, Ui.wrap());
        root.addView(bar);

        banner = Ui.colored(a, "ROOT SHELL: every command runs as root with full control of the device. "
                + "There is no undo; mistakes can make the device unbootable.", 13, Ui.RED);
        banner.setPadding(dp(12), dp(4), dp(12), dp(4));
        root.addView(banner);
        status = Ui.muted(a, "Not connected. The terminal is off unless the daemon config enables it.", 12);
        status.setPadding(dp(12), 0, dp(12), dp(4));
        root.addView(status);

        term = new TermView(a);
        root.addView(term, new LinearLayout.LayoutParams(Ui.MATCH, 0, 1f));
        root.addView(keys());
        pick(false);
        return root;
    }

    private View keys() {
        HorizontalScrollView s = new HorizontalScrollView(a);
        LinearLayout row = Ui.horizontal(a);
        key(row, "Esc", () -> send(new byte[]{0x1b}));
        key(row, "Tab", () -> send(new byte[]{'\t'}));
        ctrlKey = key(row, "Ctrl", () -> {
            ctrl = !ctrl;
            ctrlKey.setSelected(ctrl);
            ctrlKey.setAlpha(ctrl ? 1f : 0.7f);
        });
        ctrlKey.setAlpha(0.7f);
        key(row, "↑", () -> arrow('A'));
        key(row, "↓", () -> arrow('B'));
        key(row, "←", () -> arrow('D'));
        key(row, "→", () -> arrow('C'));
        key(row, "^C", () -> send(new byte[]{3}));
        key(row, "^D", () -> send(new byte[]{4}));
        key(row, "|", () -> send(new byte[]{'|'}));
        key(row, "~", () -> send(new byte[]{'~'}));
        key(row, "/", () -> send(new byte[]{'/'}));
        key(row, "-", () -> send(new byte[]{'-'}));
        s.addView(row);
        return s;
    }

    private Button key(LinearLayout row, String label, Runnable r) {
        Button b = Ui.flat(a, label);
        b.setMinWidth(dp(48));
        b.setTypeface(Typeface.MONOSPACE);
        b.setOnClickListener(v -> {
            r.run();
            term.requestFocus();
        });
        row.addView(b, Ui.wrap());
        return b;
    }

    private void arrow(char dir) {
        send(VtScreen.arrow(dir, term.screen.applicationCursorKeys()));
    }

    private void pick(boolean r) {
        if (stream != null || job != null) {
            Ui.select(mode, root ? 1 : 0); // no switching while connected
            Ui.toast(a, "Disconnect first");
            return;
        }
        root = r;
        Ui.select(mode, r ? 1 : 0);
        banner.setVisibility(r ? View.VISIBLE : View.GONE);
    }

    @Override
    void refresh() {
        view();
    }

    @Override
    boolean back() {
        return false; // the session keeps running while other screens are shown
    }

    private void toggle() {
        if (job != null) {
            disconnect();
            return;
        }
        if (root) {
            Ui.confirm(a, "Root shell", "Open a root shell on the device? Commands run with full control of the device.",
                    "Open root shell", true, this::start);
        } else {
            start();
        }
    }

    private void start() {
        final boolean r = root;
        final int rows = term.screen.rows(), cols = term.screen.cols();
        connect.setText("Disconnect");
        status.setText("Connecting…");
        term.reset();
        job = a.job(Daemon.caps(Daemon.terminalCap(r)), Daemon.TIMEOUT_MS, c -> {
            TerminalStream t = Daemon.openTerminal(c, r, rows, cols);
            stream = t;
            TerminalOpenInfo info = t.info();
            Daemon.post(() -> opened(info));
            while (true) {
                TerminalStream.Event e = t.next();
                if (e.exit != null) {
                    try {
                        t.close();
                    } catch (java.io.IOException ignored) {
                        // the daemon ends the session anyway after the exit
                    }
                    return e.exit.getReason() + (e.exit.getSignal() != 0 ? " (signal " + e.exit.getSignal() + ")" : " (code " + e.exit.getExitCode() + ")");
                }
                byte[] out = e.output;
                Daemon.post(() -> term.feed(out));
            }
        }, (h, why) -> ended("Session ended: " + why), e -> {
            boolean cancelled = e instanceof Daemon.Cancelled;
            ended(cancelled ? "Disconnected." : "Not connected.");
            if (!cancelled) Ui.error(a, "Terminal", e);
        });
    }

    private void opened(TerminalOpenInfo i) {
        StringBuilder sb = new StringBuilder();
        sb.append(i.getUid() == 0 ? "Root shell" : "Shell (uid " + i.getUid() + ")");
        if (!i.getSelinuxContext().isEmpty()) sb.append(" · ").append(i.getSelinuxContext());
        if (!i.getNote().isEmpty()) sb.append("\n").append(i.getNote());
        status.setText(sb);
        status.setTextColor(i.getShellSandbox() ? status.getCurrentTextColor() : Ui.AMBER);
        term.requestFocus();
        term.showKeyboard();
    }

    private void ended(String why) {
        job = null;
        stream = null;
        connect.setText("Connect");
        status.setText(why);
    }

    private void disconnect() {
        TerminalStream t = stream;
        Daemon.Job j = job;
        writer.execute(() -> {
            if (t != null) {
                try {
                    t.close(); // the daemon kills the shell's process group
                } catch (java.io.IOException ignored) {
                    // connection already gone
                }
            }
            if (j != null) Daemon.post(j::cancel);
        });
    }

    /** Sends typed bytes (Ctrl applied once to the next key). */
    void send(byte[] data) {
        TerminalStream t = stream;
        if (t == null || data.length == 0) return;
        if (ctrl && data.length == 1) {
            int c = VtScreen.ctrl(data[0] & 0xff);
            if (c >= 0) data = new byte[]{(byte) c};
            ctrl = false;
            ctrlKey.setSelected(false);
            ctrlKey.setAlpha(0.7f);
        }
        byte[] d = data;
        writer.execute(() -> {
            try {
                t.stdin(d);
            } catch (java.io.IOException ignored) {
                // the reader sees the broken connection and ends the session
            }
        });
    }

    private void resized(int rows, int cols) {
        TerminalStream t = stream;
        if (t == null) return;
        writer.execute(() -> {
            try {
                t.resize(rows, cols);
            } catch (java.io.IOException ignored) {
                // as above
            }
        });
    }

    /** The terminal surface: draws the VtScreen, takes key events and IME text. */
    private final class TermView extends View {
        VtScreen screen = new VtScreen(24, 80, SCROLLBACK, TerminalTab.this::send);
        private final Paint text = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint fill = new Paint();
        private float cw, ch, ascent;
        /** Lines scrolled back into the history (0 = live screen). */
        private int scroll;
        private float dragY;

        TermView(Context ctx) {
            super(ctx);
            setFocusable(true);
            setFocusableInTouchMode(true);
            text.setTypeface(Typeface.MONOSPACE);
            text.setTextSize(Ui.dp(ctx, 12));
            Paint.FontMetrics fm = text.getFontMetrics();
            cw = text.measureText("M");
            ch = (float) Math.ceil(fm.descent - fm.ascent);
            ascent = -fm.ascent;
            setBackgroundColor(0xff000000);
            setOnClickListener(v -> {
                requestFocus();
                showKeyboard();
            });
        }

        void reset() {
            screen = new VtScreen(screen.rows(), screen.cols(), SCROLLBACK, TerminalTab.this::send);
            scroll = 0;
            invalidate();
        }

        void feed(byte[] data) {
            screen.feed(data);
            scroll = 0;
            invalidate();
        }

        void showKeyboard() {
            InputMethodManager imm = (InputMethodManager) getContext().getSystemService(Context.INPUT_METHOD_SERVICE);
            if (imm != null) imm.showSoftInput(this, InputMethodManager.SHOW_IMPLICIT);
        }

        @Override
        protected void onSizeChanged(int w, int h, int ow, int oh) {
            int cols = Math.max(10, (int) ((w - getPaddingLeft() - getPaddingRight()) / cw));
            int rows = Math.max(4, (int) ((h - getPaddingTop() - getPaddingBottom()) / ch));
            if (rows != screen.rows() || cols != screen.cols()) {
                screen.resize(rows, cols);
                resized(rows, cols); // rotation, keyboard shown or hidden
            }
        }

        @Override
        public boolean onTouchEvent(android.view.MotionEvent e) {
            // Vertical drag scrolls the main screen's history.
            switch (e.getActionMasked()) {
                case android.view.MotionEvent.ACTION_DOWN:
                    dragY = e.getY();
                    break;
                case android.view.MotionEvent.ACTION_MOVE: {
                    int lines = (int) ((e.getY() - dragY) / ch);
                    if (lines != 0 && !screen.alternateScreen()) {
                        scroll = Math.max(0, Math.min(screen.scrollbackSize(), scroll + lines));
                        dragY = e.getY();
                        invalidate();
                        return true;
                    }
                    break;
                }
                default:
            }
            return super.onTouchEvent(e);
        }

        @Override
        protected void onDraw(Canvas c) {
            int rows = screen.rows(), cols = screen.cols();
            int sb = screen.scrollbackSize();
            char[] one = new char[2];
            for (int r = 0; r < rows; r++) {
                int[] chars, attrs;
                int src = r - scroll; // < 0: a scrollback line
                if (src < 0) {
                    int[][] l = screen.scrollbackLine(sb + src);
                    chars = l[0];
                    attrs = l[1];
                } else {
                    chars = null;
                    attrs = null;
                }
                float y = getPaddingTop() + r * ch;
                for (int col = 0; col < cols; col++) {
                    int cp, at;
                    if (chars != null) {
                        if (col >= chars.length) break;
                        cp = chars[col];
                        at = attrs[col];
                    } else {
                        cp = screen.charAt(src, col);
                        at = screen.attrAt(src, col);
                    }
                    int fl = VtScreen.flags(at);
                    int fg = VtScreen.fg(at), bg = VtScreen.bg(at);
                    int fgc = fg == VtScreen.DEFAULT_COLOR ? 0xffd0d0d0 : VtScreen.argb((fl & VtScreen.BOLD) != 0 && fg < 8 ? fg + 8 : fg);
                    int bgc = bg == VtScreen.DEFAULT_COLOR ? 0xff000000 : VtScreen.argb(bg);
                    boolean cursor = chars == null && scroll == 0 && screen.cursorVisible() && src == screen.cursorY() && col == screen.cursorX();
                    if (((fl & VtScreen.REVERSE) != 0) != cursor) {
                        int t = fgc;
                        fgc = bgc;
                        bgc = t;
                    }
                    float x = getPaddingLeft() + col * cw;
                    if (bgc != 0xff000000) {
                        fill.setColor(bgc);
                        c.drawRect(x, y, x + cw, y + ch, fill);
                    }
                    if (cp != ' ') {
                        text.setColor(fgc);
                        text.setFakeBoldText((fl & VtScreen.BOLD) != 0);
                        text.setUnderlineText((fl & VtScreen.UNDERLINE) != 0);
                        int n = Character.toChars(cp, one, 0);
                        c.drawText(one, 0, n, x, y + ascent, text);
                    } else if ((fl & VtScreen.UNDERLINE) != 0) {
                        fill.setColor(fgc);
                        c.drawRect(x, y + ch - 2, x + cw, y + ch, fill);
                    }
                }
            }
        }

        @Override
        public boolean onCheckIsTextEditor() {
            return true;
        }

        @Override
        public InputConnection onCreateInputConnection(EditorInfo out) {
            // No suggestions or auto-correct; keys arrive as text or key events.
            out.inputType = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
            out.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_FULLSCREEN | EditorInfo.IME_ACTION_NONE;
            return new BaseInputConnection(this, false) {
                @Override
                public boolean commitText(CharSequence t, int newCursorPosition) {
                    String s = t.toString().replace('\n', '\r');
                    send(s.getBytes(StandardCharsets.UTF_8));
                    return true;
                }

                @Override
                public boolean deleteSurroundingText(int before, int after) {
                    for (int i = 0; i < before; i++) send(new byte[]{0x7f});
                    return true;
                }

                @Override
                public boolean performEditorAction(int action) {
                    send(new byte[]{'\r'});
                    return true;
                }
            };
        }

        @Override
        public boolean onKeyDown(int code, KeyEvent e) {
            byte[] b = keyBytes(code, e);
            if (b == null) return super.onKeyDown(code, e);
            send(b);
            return true;
        }

        private byte[] keyBytes(int code, KeyEvent e) {
            boolean app = screen.applicationCursorKeys();
            switch (code) {
                case KeyEvent.KEYCODE_ENTER:
                case KeyEvent.KEYCODE_NUMPAD_ENTER: return new byte[]{'\r'};
                case KeyEvent.KEYCODE_DEL: return new byte[]{0x7f};
                case KeyEvent.KEYCODE_FORWARD_DEL: return "\u001b[3~".getBytes(StandardCharsets.US_ASCII);
                case KeyEvent.KEYCODE_TAB: return new byte[]{'\t'};
                case KeyEvent.KEYCODE_ESCAPE: return new byte[]{0x1b};
                case KeyEvent.KEYCODE_DPAD_UP: return VtScreen.arrow('A', app);
                case KeyEvent.KEYCODE_DPAD_DOWN: return VtScreen.arrow('B', app);
                case KeyEvent.KEYCODE_DPAD_RIGHT: return VtScreen.arrow('C', app);
                case KeyEvent.KEYCODE_DPAD_LEFT: return VtScreen.arrow('D', app);
                case KeyEvent.KEYCODE_MOVE_HOME: return "\u001b[H".getBytes(StandardCharsets.US_ASCII);
                case KeyEvent.KEYCODE_MOVE_END: return "\u001b[F".getBytes(StandardCharsets.US_ASCII);
                case KeyEvent.KEYCODE_PAGE_UP: return "\u001b[5~".getBytes(StandardCharsets.US_ASCII);
                case KeyEvent.KEYCODE_PAGE_DOWN: return "\u001b[6~".getBytes(StandardCharsets.US_ASCII);
                default:
            }
            int u = e.getUnicodeChar(e.getMetaState() & ~KeyEvent.META_CTRL_MASK);
            if (u == 0) return null;
            if (e.isCtrlPressed()) {
                int c = VtScreen.ctrl(u);
                if (c >= 0) return new byte[]{(byte) c};
            }
            return new String(Character.toChars(u)).getBytes(StandardCharsets.UTF_8);
        }
    }
}
