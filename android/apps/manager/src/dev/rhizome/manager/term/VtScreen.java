package dev.rhizome.manager.term;

import java.nio.charset.StandardCharsets;
import java.util.ArrayDeque;
import java.util.Arrays;

/**
 * A compact VT100/xterm screen model for the manager's terminal (docs/TERMINAL.md). Pure Java
 * (no Android classes) so that it is unit-tested on the host by scripts/build_apks.py.
 *
 * Supported, which covers mksh, toybox top/vi-style full-screen tools and colored ls output:
 * UTF-8; C0 controls (BS, HT, LF/VT/FF, CR, BEL ignored); ESC 7/8 D E M c; ESC ( ) charset
 * designations (ignored); OSC (title; ignored); CSI A B C D E F G H f d J K L M P @ X S T m r
 * s u n c h l (modes ?1 application cursor keys, ?7 autowrap, ?25 cursor, ?47/?1047/?1049
 * alternate screen, 4 insert); SGR bold/underline/reverse, 8/16/256 colors (true colors are
 * mapped to the 256-color cube); xterm's deferred wrap; a scroll region; scrollback for the
 * main screen. Not supported: double-width characters (every code point takes one cell),
 * combining marks, mouse reporting, other character sets.
 *
 * Not thread-safe: feed and draw from one thread (the UI thread).
 */
public final class VtScreen {
    /** Sends answers to queries (cursor position report, device attributes) to the host. */
    public interface Responder {
        void respond(byte[] data);
    }

    public static final int DEFAULT_COLOR = 256;
    public static final int BOLD = 1, UNDERLINE = 2, REVERSE = 4;
    private static final int DEFAULT_ATTR = attr(DEFAULT_COLOR, DEFAULT_COLOR, 0);
    private static final int MAX_PARAMS = 16;

    public static int attr(int fg, int bg, int flags) {
        return (fg & 0x1ff) | ((bg & 0x1ff) << 9) | (flags << 18);
    }

    public static int fg(int attr) {
        return attr & 0x1ff;
    }

    public static int bg(int attr) {
        return (attr >> 9) & 0x1ff;
    }

    public static int flags(int attr) {
        return attr >>> 18;
    }

    private int rows, cols;
    private int[][] chars, attrs;
    /** The other buffer while the alternate screen is shown (main buffer saved here). */
    private int[][] savedChars, savedAttrs;
    private boolean alt;
    private final ArrayDeque<int[][]> scrollback = new ArrayDeque<>(); // {chars, attrs} per line
    private final int maxScrollback;

    private int x, y;
    private boolean wrapPending;
    private int top, bottom; // scroll region, inclusive
    private int cur = DEFAULT_ATTR;
    private int savedX, savedY, savedAttr = DEFAULT_ATTR;
    private boolean autowrap = true, insertMode, cursorVisible = true, appCursor;
    private boolean[] tabs;
    private final Responder responder;

    // parser
    private static final int GROUND = 0, ESC = 1, CSI = 2, OSC = 3, OSC_ESC = 4, CHARSET = 5;
    private int state = GROUND;
    private final int[] params = new int[MAX_PARAMS];
    private int nparams;
    private boolean paramStarted;
    private char privateMark;
    // UTF-8
    private int utf8Need, utf8Cp;

    public VtScreen(int rows, int cols, int maxScrollback, Responder responder) {
        this.maxScrollback = maxScrollback;
        this.responder = responder;
        this.rows = Math.max(1, rows);
        this.cols = Math.max(1, cols);
        chars = blank(this.rows, this.cols, ' ');
        attrs = blank(this.rows, this.cols, DEFAULT_ATTR);
        top = 0;
        bottom = this.rows - 1;
        resetTabs();
    }

    private static int[][] blank(int r, int c, int v) {
        int[][] g = new int[r][c];
        for (int[] row : g) Arrays.fill(row, v);
        return g;
    }

    private void resetTabs() {
        tabs = new boolean[cols];
        for (int i = 8; i < cols; i += 8) tabs[i] = true;
    }

    public int rows() {
        return rows;
    }

    public int cols() {
        return cols;
    }

    public int cursorX() {
        return x;
    }

    public int cursorY() {
        return y;
    }

    public boolean cursorVisible() {
        return cursorVisible;
    }

    public boolean applicationCursorKeys() {
        return appCursor;
    }

    public boolean alternateScreen() {
        return alt;
    }

    public int scrollbackSize() {
        return scrollback.size();
    }

    public int charAt(int row, int col) {
        return chars[row][col];
    }

    public int attrAt(int row, int col) {
        return attrs[row][col];
    }

    /** Line {@code i} of the scrollback, 0 = oldest; {chars, attrs}, possibly of another width. */
    public int[][] scrollbackLine(int i) {
        int n = 0;
        for (int[][] l : scrollback) {
            if (n++ == i) return l;
        }
        throw new IndexOutOfBoundsException(String.valueOf(i));
    }

    /** The text of a screen row with trailing blanks removed (for tests and copy). */
    public String rowText(int row) {
        StringBuilder sb = new StringBuilder();
        for (int c = 0; c < cols; c++) sb.appendCodePoint(chars[row][c]);
        int end = sb.length();
        while (end > 0 && sb.charAt(end - 1) == ' ') end--;
        return sb.substring(0, end);
    }

    /** New size: content stays anchored at the top-left; the cursor is clamped. */
    public void resize(int newRows, int newCols) {
        newRows = Math.max(1, newRows);
        newCols = Math.max(1, newCols);
        if (newRows == rows && newCols == cols) return;
        // Keep the cursor's line visible when shrinking: push lines above it to scrollback.
        int shift = Math.max(0, y - (newRows - 1));
        for (int i = 0; i < shift; i++) {
            if (!alt) pushScrollback(chars[i], attrs[i]);
        }
        chars = copy(chars, shift, newRows, newCols, ' ');
        attrs = copy(attrs, shift, newRows, newCols, DEFAULT_ATTR);
        if (savedChars != null) {
            savedChars = copy(savedChars, 0, newRows, newCols, ' ');
            savedAttrs = copy(savedAttrs, 0, newRows, newCols, DEFAULT_ATTR);
        }
        rows = newRows;
        cols = newCols;
        y -= shift;
        x = Math.min(x, cols - 1);
        y = Math.min(y, rows - 1);
        top = 0;
        bottom = rows - 1;
        wrapPending = false;
        resetTabs();
    }

    private static int[][] copy(int[][] src, int from, int r, int c, int fill) {
        int[][] g = blank(r, c, fill);
        for (int i = 0; i < r && i + from < src.length; i++) {
            System.arraycopy(src[i + from], 0, g[i], 0, Math.min(c, src[i + from].length));
        }
        return g;
    }

    public void feed(byte[] data) {
        feed(data, 0, data.length);
    }

    public void feed(byte[] data, int off, int len) {
        for (int i = off; i < off + len; i++) {
            int b = data[i] & 0xff;
            if (utf8Need > 0) {
                if ((b & 0xc0) == 0x80) {
                    utf8Cp = (utf8Cp << 6) | (b & 0x3f);
                    if (--utf8Need == 0) codePoint(utf8Cp);
                    continue;
                }
                utf8Need = 0;
                codePoint(0xfffd); // truncated sequence; reprocess this byte
            }
            if (b < 0x80) {
                codePoint(b);
            } else if ((b & 0xe0) == 0xc0) {
                utf8Need = 1;
                utf8Cp = b & 0x1f;
            } else if ((b & 0xf0) == 0xe0) {
                utf8Need = 2;
                utf8Cp = b & 0x0f;
            } else if ((b & 0xf8) == 0xf0) {
                utf8Need = 3;
                utf8Cp = b & 0x07;
            } else {
                codePoint(0xfffd);
            }
        }
    }

    private void codePoint(int c) {
        switch (state) {
            case GROUND:
                if (c < 0x20 || c == 0x7f) control(c);
                else print(c);
                return;
            case ESC:
                escape(c);
                return;
            case CSI:
                csiByte(c);
                return;
            case OSC:
                if (c == 7) state = GROUND;
                else if (c == 0x1b) state = OSC_ESC;
                return;
            case OSC_ESC:
                state = c == '\\' ? GROUND : OSC;
                return;
            case CHARSET:
                state = GROUND; // the designated set is ignored
                return;
            default:
                state = GROUND;
        }
    }

    private void control(int c) {
        switch (c) {
            case 0x1b:
                state = ESC;
                return;
            case '\r':
                x = 0;
                wrapPending = false;
                return;
            case '\n':
            case 0x0b:
            case 0x0c:
                lineFeed();
                return;
            case '\b':
                if (x > 0) x--;
                wrapPending = false;
                return;
            case '\t':
                tab();
                return;
            default:
                // BEL, NUL, SO/SI, DEL...: ignored
        }
    }

    private void tab() {
        int nx = x + 1;
        while (nx < cols - 1 && !tabs[nx]) nx++;
        x = Math.min(nx, cols - 1);
        wrapPending = false;
    }

    private void print(int c) {
        if (wrapPending) {
            wrapPending = false;
            x = 0;
            lineFeed();
        }
        if (insertMode) {
            System.arraycopy(chars[y], x, chars[y], x + 1, cols - x - 1);
            System.arraycopy(attrs[y], x, attrs[y], x + 1, cols - x - 1);
        }
        chars[y][x] = c;
        attrs[y][x] = cur;
        if (x == cols - 1) {
            if (autowrap) wrapPending = true;
        } else {
            x++;
        }
    }

    private void lineFeed() {
        if (y == bottom) scrollUp(top, bottom, 1);
        else if (y < rows - 1) y++;
    }

    private void reverseIndex() {
        if (y == top) scrollDown(top, bottom, 1);
        else if (y > 0) y--;
    }

    private void pushScrollback(int[] c, int[] a) {
        if (maxScrollback <= 0) return;
        scrollback.addLast(new int[][]{c.clone(), a.clone()});
        while (scrollback.size() > maxScrollback) scrollback.removeFirst();
    }

    private void scrollUp(int from, int to, int n) {
        n = Math.min(n, to - from + 1);
        for (int k = 0; k < n; k++) {
            if (from == 0 && !alt) pushScrollback(chars[from], attrs[from]);
            int[] c = chars[from], a = attrs[from];
            System.arraycopy(chars, from + 1, chars, from, to - from);
            System.arraycopy(attrs, from + 1, attrs, from, to - from);
            Arrays.fill(c, ' ');
            Arrays.fill(a, bgOnly());
            chars[to] = c;
            attrs[to] = a;
        }
    }

    private void scrollDown(int from, int to, int n) {
        n = Math.min(n, to - from + 1);
        for (int k = 0; k < n; k++) {
            int[] c = chars[to], a = attrs[to];
            System.arraycopy(chars, from, chars, from + 1, to - from);
            System.arraycopy(attrs, from, attrs, from + 1, to - from);
            Arrays.fill(c, ' ');
            Arrays.fill(a, bgOnly());
            chars[from] = c;
            attrs[from] = a;
        }
    }

    /** Erased cells keep the current background color (like xterm). */
    private int bgOnly() {
        return attr(DEFAULT_COLOR, bg(cur), 0);
    }

    private void escape(int c) {
        state = GROUND;
        switch (c) {
            case '[':
                state = CSI;
                nparams = 0;
                paramStarted = false;
                privateMark = 0;
                Arrays.fill(params, 0);
                return;
            case ']':
                state = OSC;
                return;
            case '(':
            case ')':
            case '*':
            case '+':
                state = CHARSET;
                return;
            case '7':
                saveCursor();
                return;
            case '8':
                restoreCursor();
                return;
            case 'D':
                lineFeed();
                return;
            case 'E':
                x = 0;
                lineFeed();
                return;
            case 'M':
                reverseIndex();
                return;
            case 'H':
                if (x < cols) tabs[x] = true;
                return;
            case 'c':
                reset();
                return;
            default:
                // '=', '>' (keypad modes) and others: ignored
        }
    }

    private void reset() {
        if (alt) setAlt(false);
        chars = blank(rows, cols, ' ');
        attrs = blank(rows, cols, DEFAULT_ATTR);
        x = y = 0;
        cur = DEFAULT_ATTR;
        top = 0;
        bottom = rows - 1;
        autowrap = true;
        insertMode = false;
        cursorVisible = true;
        appCursor = false;
        wrapPending = false;
        resetTabs();
    }

    private void saveCursor() {
        savedX = x;
        savedY = y;
        savedAttr = cur;
    }

    private void restoreCursor() {
        x = Math.min(savedX, cols - 1);
        y = Math.min(savedY, rows - 1);
        cur = savedAttr;
        wrapPending = false;
    }

    private void csiByte(int c) {
        if (c >= '0' && c <= '9') {
            if (nparams == 0) nparams = 1;
            if (nparams <= MAX_PARAMS) params[nparams - 1] = Math.min(params[nparams - 1] * 10 + (c - '0'), 99999);
            paramStarted = true;
        } else if (c == ';' || c == ':') {
            if (nparams == 0) nparams = 1;
            if (nparams < MAX_PARAMS) nparams++;
            paramStarted = true;
        } else if ((c == '?' || c == '>' || c == '=' || c == '!') && !paramStarted) {
            privateMark = (char) c;
        } else if (c >= 0x40 && c <= 0x7e) {
            state = GROUND;
            csi((char) c);
        } else if (c < 0x20) {
            control(c); // controls are executed inside CSI too
        }
        // intermediates (0x20-0x2f) are ignored
    }

    private int p(int i, int def) {
        return i < nparams && params[i] != 0 ? params[i] : def;
    }

    private void csi(char f) {
        if (privateMark == '?' && (f == 'h' || f == 'l')) {
            for (int i = 0; i < Math.max(1, nparams); i++) privateMode(params[i], f == 'h');
            return;
        }
        if (privateMark != 0 && privateMark != '?') return; // e.g. CSI > c: ignored
        wrapPending = false;
        int n = p(0, 1);
        switch (f) {
            case 'A': y = Math.max(y < top ? 0 : top, y - n); break;
            case 'B': y = Math.min(y > bottom ? rows - 1 : bottom, y + n); break;
            case 'C': x = Math.min(cols - 1, x + n); break;
            case 'D': x = Math.max(0, x - n); break;
            case 'E': x = 0; y = Math.min(rows - 1, y + n); break;
            case 'F': x = 0; y = Math.max(0, y - n); break;
            case 'G': case '`': x = clamp(n - 1, cols); break;
            case 'd': y = clamp(n - 1, rows); break;
            case 'H': case 'f': y = clamp(p(0, 1) - 1, rows); x = clamp(p(1, 1) - 1, cols); break;
            case 'J': eraseDisplay(p(0, 0)); break;
            case 'K': eraseLine(p(0, 0)); break;
            case 'L': if (y >= top && y <= bottom) scrollDown(y, bottom, n); break;
            case 'M': if (y >= top && y <= bottom) scrollUp2(y, bottom, n); break;
            case 'P': deleteChars(n); break;
            case '@': insertChars(n); break;
            case 'X': fill(y, x, Math.min(cols, x + n)); break;
            case 'S': scrollUp(top, bottom, n); break;
            case 'T': scrollDown(top, bottom, n); break;
            case 'm': sgr(); break;
            case 'r': {
                int t = p(0, 1) - 1, b = p(1, rows) - 1;
                if (t < b && b < rows) {
                    top = t;
                    bottom = b;
                    x = 0;
                    y = 0;
                }
                break;
            }
            case 's': saveCursor(); break;
            case 'u': restoreCursor(); break;
            case 'h': case 'l': if (p(0, 0) == 4) insertMode = f == 'h'; break;
            case 'n':
                if (p(0, 0) == 6) respond("\u001b[" + (y + 1) + ";" + (x + 1) + "R");
                else if (p(0, 0) == 5) respond("\u001b[0n");
                break;
            case 'c': respond("\u001b[?1;2c"); break; // VT100 with advanced video
            case 'g': if (p(0, 0) == 3) Arrays.fill(tabs, false); else if (x < cols) tabs[x] = false; break;
            default: // 't' (window ops) and others: ignored
        }
    }

    /** Delete lines: like scrollUp but never feeds the scrollback. */
    private void scrollUp2(int from, int to, int n) {
        n = Math.min(n, to - from + 1);
        for (int k = 0; k < n; k++) {
            int[] c = chars[from], a = attrs[from];
            System.arraycopy(chars, from + 1, chars, from, to - from);
            System.arraycopy(attrs, from + 1, attrs, from, to - from);
            Arrays.fill(c, ' ');
            Arrays.fill(a, bgOnly());
            chars[to] = c;
            attrs[to] = a;
        }
    }

    private static int clamp(int v, int n) {
        return Math.max(0, Math.min(n - 1, v));
    }

    private void respond(String s) {
        if (responder != null) responder.respond(s.getBytes(StandardCharsets.US_ASCII));
    }

    private void privateMode(int m, boolean on) {
        switch (m) {
            case 1: appCursor = on; break;
            case 7: autowrap = on; break;
            case 25: cursorVisible = on; break;
            case 47: case 1047: setAlt(on); break;
            case 1049:
                if (on) {
                    saveCursor();
                    setAlt(true);
                    eraseDisplay(2);
                } else {
                    setAlt(false);
                    restoreCursor();
                }
                break;
            default: // mouse modes, bracketed paste, ...: ignored
        }
    }

    private void setAlt(boolean on) {
        if (on == alt) return;
        if (on) {
            savedChars = chars;
            savedAttrs = attrs;
            chars = blank(rows, cols, ' ');
            attrs = blank(rows, cols, DEFAULT_ATTR);
        } else {
            chars = savedChars;
            attrs = savedAttrs;
            savedChars = savedAttrs = null;
        }
        alt = on;
        top = 0;
        bottom = rows - 1;
    }

    private void fill(int row, int from, int to) {
        Arrays.fill(chars[row], from, to, ' ');
        Arrays.fill(attrs[row], from, to, bgOnly());
    }

    private void eraseLine(int mode) {
        if (mode == 0) fill(y, x, cols);
        else if (mode == 1) fill(y, 0, x + 1);
        else fill(y, 0, cols);
    }

    private void eraseDisplay(int mode) {
        if (mode == 0) {
            fill(y, x, cols);
            for (int r = y + 1; r < rows; r++) fill(r, 0, cols);
        } else if (mode == 1) {
            for (int r = 0; r < y; r++) fill(r, 0, cols);
            fill(y, 0, x + 1);
        } else {
            for (int r = 0; r < rows; r++) fill(r, 0, cols);
            if (mode == 3) scrollback.clear();
        }
    }

    private void deleteChars(int n) {
        n = Math.min(n, cols - x);
        System.arraycopy(chars[y], x + n, chars[y], x, cols - x - n);
        System.arraycopy(attrs[y], x + n, attrs[y], x, cols - x - n);
        fill(y, cols - n, cols);
    }

    private void insertChars(int n) {
        n = Math.min(n, cols - x);
        System.arraycopy(chars[y], x, chars[y], x + n, cols - x - n);
        System.arraycopy(attrs[y], x, attrs[y], x + n, cols - x - n);
        fill(y, x, x + n);
    }

    private void sgr() {
        if (nparams == 0) {
            cur = DEFAULT_ATTR;
            return;
        }
        int fg = fg(cur), bg = bg(cur), fl = flags(cur);
        for (int i = 0; i < nparams; i++) {
            int v = params[i];
            if (v == 0) { fg = DEFAULT_COLOR; bg = DEFAULT_COLOR; fl = 0; }
            else if (v == 1) fl |= BOLD;
            else if (v == 4) fl |= UNDERLINE;
            else if (v == 7) fl |= REVERSE;
            else if (v == 22) fl &= ~BOLD;
            else if (v == 24) fl &= ~UNDERLINE;
            else if (v == 27) fl &= ~REVERSE;
            else if (v >= 30 && v <= 37) fg = v - 30;
            else if (v == 39) fg = DEFAULT_COLOR;
            else if (v >= 40 && v <= 47) bg = v - 40;
            else if (v == 49) bg = DEFAULT_COLOR;
            else if (v >= 90 && v <= 97) fg = v - 90 + 8;
            else if (v >= 100 && v <= 107) bg = v - 100 + 8;
            else if ((v == 38 || v == 48) && i + 1 < nparams) {
                int color;
                if (params[i + 1] == 5 && i + 2 < nparams) {
                    color = params[i + 2] & 0xff;
                    i += 2;
                } else if (params[i + 1] == 2 && i + 4 < nparams) {
                    color = cube(params[i + 2], params[i + 3], params[i + 4]);
                    i += 4;
                } else {
                    break;
                }
                if (v == 38) fg = color;
                else bg = color;
            }
        }
        cur = attr(fg, bg, fl);
    }

    /** The bytes of an arrow key ('A' up, 'B' down, 'C' right, 'D' left) in the current cursor-key mode. */
    public static byte[] arrow(char dir, boolean applicationMode) {
        return ((applicationMode ? "\u001bO" : "\u001b[") + dir).getBytes(StandardCharsets.US_ASCII);
    }

    /** Ctrl+key: letters and @[\]^_ map to 0-31, '?' to DEL; other keys are unchanged (-1). */
    public static int ctrl(int c) {
        if (c >= 'a' && c <= 'z') return c - 'a' + 1;
        if (c >= '@' && c <= '_') return c - '@';
        if (c == ' ') return 0;
        if (c == '?') return 0x7f;
        return -1;
    }

    /** Nearest xterm 6x6x6 cube color for a true color. */
    static int cube(int r, int g, int b) {
        return 16 + 36 * level(r) + 6 * level(g) + level(b);
    }

    private static int level(int v) {
        v = Math.max(0, Math.min(255, v));
        return v < 48 ? 0 : v < 115 ? 1 : (v - 35) / 40;
    }

    /** ARGB of xterm color {@code i} (0-255). */
    public static int argb(int i) {
        final int[] base = {
                0x000000, 0xcd0000, 0x00cd00, 0xcdcd00, 0x0000ee, 0xcd00cd, 0x00cdcd, 0xe5e5e5,
                0x7f7f7f, 0xff0000, 0x00ff00, 0xffff00, 0x5c5cff, 0xff00ff, 0x00ffff, 0xffffff};
        if (i < 16) return 0xff000000 | base[i];
        if (i < 232) {
            int c = i - 16;
            int[] l = {0, 95, 135, 175, 215, 255};
            return 0xff000000 | (l[c / 36] << 16) | (l[(c / 6) % 6] << 8) | l[c % 6];
        }
        int g = 8 + (i - 232) * 10;
        return 0xff000000 | (g << 16) | (g << 8) | g;
    }
}
