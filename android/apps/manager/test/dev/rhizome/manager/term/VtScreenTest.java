package dev.rhizome.manager.term;

import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;

/**
 * Host unit test for {@link VtScreen} (no Android classes, no test framework). Run by
 * scripts/build_apks.py next to FrameChannelTest.
 */
public final class VtScreenTest {
    private static int passed;

    public static void main(String[] args) {
        printingAndWrap();
        controlsAndTabs();
        cursorMovementAndErase();
        sgrColors();
        scrollRegionAndScrollback();
        alternateScreen();
        utf8();
        queriesAndModes();
        insertDeleteAndResize();
        keys();
        System.out.println("VtScreenTest: " + passed + " tests passed");
    }

    static void check(boolean ok, String what) {
        if (!ok) throw new AssertionError(what);
    }

    static void eq(Object got, Object want, String what) {
        if (!String.valueOf(got).equals(String.valueOf(want))) throw new AssertionError(what + ": got <" + got + "> want <" + want + ">");
    }

    static void ok(String name) {
        passed++;
        System.out.println("ok  " + name);
    }

    static VtScreen screen(int rows, int cols) {
        return new VtScreen(rows, cols, 100, null);
    }

    static void feed(VtScreen s, String text) {
        s.feed(text.getBytes(StandardCharsets.UTF_8));
    }

    static void printingAndWrap() {
        VtScreen s = screen(3, 5);
        feed(s, "hello");
        eq(s.rowText(0), "hello", "row 0");
        eq(s.cursorX(), 4, "deferred wrap keeps the cursor on the last column");
        feed(s, "!");
        eq(s.rowText(1), "!", "wrapped");
        eq(s.cursorY(), 1, "y");
        feed(s, "\u001b[?7l\r\nabcdefg");
        eq(s.rowText(2), "abcdg", "no autowrap: the last column is overwritten");
        ok("printing and wrap");
    }

    static void controlsAndTabs() {
        VtScreen s = screen(3, 20);
        feed(s, "ab\bX\tY\r\nZ");
        eq(s.rowText(0), "aX      Y", "BS, HT");
        eq(s.rowText(1), "Z", "CR LF");
        feed(s, "\u0007"); // BEL ignored
        eq(s.cursorX(), 1, "BEL does not move");
        ok("controls and tabs");
    }

    static void cursorMovementAndErase() {
        VtScreen s = screen(5, 10);
        feed(s, "1111111111222222222233333333334444444444");
        feed(s, "\u001b[2;3H");
        eq(s.cursorY() + "," + s.cursorX(), "1,2", "CUP");
        feed(s, "\u001b[K");
        eq(s.rowText(1), "22", "EL 0");
        feed(s, "\u001b[1K");
        eq(s.rowText(1), "", "EL 1");
        feed(s, "\u001b[A\u001b[2C\u001b[1B\u001b[D");
        eq(s.cursorY() + "," + s.cursorX(), "1,3", "CUU CUF CUD CUB");
        feed(s, "\u001b[3;5H\u001b[J");
        eq(s.rowText(2), "3333", "ED 0 keeps the start of the line");
        eq(s.rowText(3), "", "ED 0 clears below");
        eq(s.rowText(0), "1111111111", "ED 0 keeps above");
        feed(s, "\u001b[2J");
        for (int r = 0; r < 5; r++) eq(s.rowText(r), "", "ED 2 row " + r);
        feed(s, "\u001b[10;99H");
        eq(s.cursorY() + "," + s.cursorX(), "4,9", "CUP clamps");
        feed(s, "\u001b[3G\u001b[2d");
        eq(s.cursorY() + "," + s.cursorX(), "1,2", "CHA, VPA");
        ok("cursor movement and erase");
    }

    static void sgrColors() {
        VtScreen s = screen(2, 20);
        feed(s, "\u001b[1;31mR\u001b[0mN\u001b[38;5;200;48;5;17mX\u001b[7;4mY\u001b[39;49;27;24;22mZ\u001b[92mG\u001b[38;2;255;0;0mT");
        int r = s.attrAt(0, 0);
        check(VtScreen.fg(r) == 1 && (VtScreen.flags(r) & VtScreen.BOLD) != 0, "bold red");
        int n = s.attrAt(0, 1);
        check(VtScreen.fg(n) == VtScreen.DEFAULT_COLOR && VtScreen.bg(n) == VtScreen.DEFAULT_COLOR && VtScreen.flags(n) == 0, "reset");
        int x = s.attrAt(0, 2);
        check(VtScreen.fg(x) == 200 && VtScreen.bg(x) == 17, "256 colors");
        int y = s.attrAt(0, 3);
        check((VtScreen.flags(y) & (VtScreen.REVERSE | VtScreen.UNDERLINE)) == (VtScreen.REVERSE | VtScreen.UNDERLINE), "reverse underline");
        int z = s.attrAt(0, 4);
        check(VtScreen.fg(z) == VtScreen.DEFAULT_COLOR && VtScreen.flags(z) == 0, "attributes off");
        eq(VtScreen.fg(s.attrAt(0, 5)), 10, "bright green");
        eq(VtScreen.fg(s.attrAt(0, 6)), 196, "true color mapped to the cube");
        eq(Integer.toHexString(VtScreen.argb(196)), "ffff0000", "palette");
        eq(Integer.toHexString(VtScreen.argb(232)), "ff080808", "gray ramp");
        // Erase uses the current background.
        feed(s, "\u001b[44m\u001b[2;1H\u001b[K");
        eq(VtScreen.bg(s.attrAt(1, 10)), 4, "erase with background");
        ok("SGR colors");
    }

    static void scrollRegionAndScrollback() {
        VtScreen s = screen(4, 6);
        feed(s, "a\r\nb\r\nc\r\nd\r\ne");
        eq(s.rowText(0), "b", "scrolled");
        eq(s.scrollbackSize(), 1, "scrollback");
        eq(new String(s.scrollbackLine(0)[0], 0, 1), "a", "scrollback content");
        feed(s, "\u001b[2;3r"); // region rows 2-3, cursor home
        eq(s.cursorY(), 0, "DECSTBM homes the cursor");
        feed(s, "\u001b[3;1H\nX");
        eq(s.rowText(0), "b", "row above the region untouched");
        eq(s.rowText(1), "d", "region scrolled");
        eq(s.rowText(2), "X", "new line in the region");
        eq(s.rowText(3), "e", "row below the region untouched");
        eq(s.scrollbackSize(), 1, "region scrolls do not feed the scrollback");
        feed(s, "\u001b[2;1H\u001bM");
        eq(s.rowText(1), "", "reverse index scrolls the region down");
        eq(s.rowText(2), "d", "moved down");
        feed(s, "\u001b[r\u001b[2;1H\u001b[L");
        eq(s.rowText(1), "", "IL");
        feed(s, "\u001b[M");
        eq(s.rowText(1), "", "DL");
        ok("scroll region and scrollback");
    }

    static void alternateScreen() {
        VtScreen s = screen(3, 10);
        feed(s, "main\u001b[?1049h");
        check(s.alternateScreen(), "alt on");
        eq(s.rowText(0), "", "alt is blank");
        feed(s, "\u001b[Hfull screen");
        feed(s, "\u001b[?1049l");
        check(!s.alternateScreen(), "alt off");
        eq(s.rowText(0), "main", "main restored");
        eq(s.cursorX(), 4, "cursor restored");
        ok("alternate screen");
    }

    static void utf8() {
        VtScreen s = screen(2, 10);
        byte[] b = "é€😀".getBytes(StandardCharsets.UTF_8);
        s.feed(b, 0, 3); // split inside the euro sign
        s.feed(b, 3, b.length - 3);
        eq(s.rowText(0), "é€😀", "multi-byte across feeds");
        s.feed(new byte[]{(byte) 0xff, 'a', (byte) 0xe2, 'b'});
        eq(s.rowText(0), "é€😀�a�b", "invalid bytes");
        ok("UTF-8");
    }

    static void queriesAndModes() {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        VtScreen s = new VtScreen(5, 10, 0, d -> out.write(d, 0, d.length));
        feed(s, "\u001b[3;4H\u001b[6n\u001b[c");
        eq(new String(out.toByteArray(), StandardCharsets.US_ASCII), "\u001b[3;4R\u001b[?1;2c", "DSR and DA answers");
        feed(s, "\u001b[?25l\u001b[?1h");
        check(!s.cursorVisible() && s.applicationCursorKeys(), "modes on");
        feed(s, "\u001b]0;title\u0007after");
        eq(s.rowText(2), "   after", "OSC skipped");
        feed(s, "\u001b(B\u001b=x");
        eq(s.rowText(2), "   afterx", "charset and keypad sequences ignored");
        feed(s, "\u001bc");
        check(s.cursorVisible() && !s.applicationCursorKeys() && s.rowText(2).isEmpty(), "RIS");
        ok("queries and modes");
    }

    static void insertDeleteAndResize() {
        VtScreen s = screen(3, 8);
        feed(s, "abcdef\u001b[1;3H\u001b[2P");
        eq(s.rowText(0), "abef", "DCH");
        feed(s, "\u001b[2@");
        eq(s.rowText(0), "ab  ef", "ICH");
        feed(s, "\u001b[4hXY\u001b[4l");
        eq(s.rowText(0), "abXY  ef", "insert mode");
        feed(s, "\u001b[1;2H\u001b[3X");
        eq(s.rowText(0), "a     ef", "ECH");
        feed(s, "\u001b[3;1Hlast");
        s.resize(2, 4);
        eq(s.rows() + "x" + s.cols(), "2x4", "resized");
        eq(s.rowText(1), "last", "the cursor line stays visible");
        eq(s.cursorY(), 1, "cursor clamped");
        s.resize(4, 10);
        eq(s.rowText(1), "last", "growing keeps content");
        ok("insert, delete and resize");
    }

    static void keys() {
        eq(new String(VtScreen.arrow('A', false), StandardCharsets.US_ASCII), "\u001b[A", "normal cursor keys");
        eq(new String(VtScreen.arrow('D', true), StandardCharsets.US_ASCII), "\u001bOD", "application cursor keys");
        eq(VtScreen.ctrl('c'), 3, "Ctrl-C");
        eq(VtScreen.ctrl('D'), 4, "Ctrl-D");
        eq(VtScreen.ctrl('['), 27, "Ctrl-[");
        eq(VtScreen.ctrl('1'), -1, "no control code");
        ok("keys");
    }
}
