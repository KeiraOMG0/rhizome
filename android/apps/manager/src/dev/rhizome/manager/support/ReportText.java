package dev.rhizome.manager.support;

import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Date;
import java.util.List;
import java.util.Locale;
import java.util.TimeZone;

/**
 * The bug report's text format (format 1, docs/ONBOARDING.md "Bug report"), shared with
 * {@code rhizome report} (crates/cli/src/report.rs): a header, then {@code == Title ==}
 * sections of {@code key: value} lines and log tails. {@link #build} runs the redaction pass
 * over everything. Pure Java (tested on the build computer).
 */
public final class ReportText {
    public static final int FORMAT = 1;
    public static final String REDACTION_NOTE = "Wi-Fi names, IP and MAC addresses, e-mail addresses, account names, "
            + "serial numbers and phone identifiers are replaced by <...>. Read the report before you share it.";

    private final StringBuilder sb = new StringBuilder();
    private final List<Redact.Literal> literals = new ArrayList<>();

    public ReportText(String madeBy, long nowMs) {
        sb.append("Rhizome bug report (format ").append(FORMAT).append(")\n");
        sb.append("Created: ").append(utc(nowMs)).append('\n');
        sb.append("Made by: ").append(madeBy).append('\n');
        sb.append("Redacted: ").append(REDACTION_NOTE).append('\n');
    }

    static String utc(long ms) {
        SimpleDateFormat f = new SimpleDateFormat("yyyy-MM-dd HH:mm:ss 'UTC'", Locale.ROOT);
        f.setTimeZone(TimeZone.getTimeZone("UTC"));
        return f.format(new Date(ms));
    }

    /** A literal to redact everywhere (e.g. a value only this side knows is identifying). */
    public ReportText secret(String value, String label) {
        literals.add(new Redact.Literal(value, label));
        return this;
    }

    public ReportText section(String title) {
        sb.append("\n== ").append(title).append(" ==\n");
        return this;
    }

    public ReportText kv(String key, String value) {
        sb.append(key).append(": ").append(value == null || value.isEmpty() ? "-" : value.replace("\n", " ")).append('\n');
        return this;
    }

    public ReportText line(String s) {
        sb.append(s).append('\n');
        return this;
    }

    /**
     * A log section: the last {@code maxChars} of {@code text} (starting at a whole line).
     * {@code totalBytes} is the log's full size when known (-1 = unknown).
     */
    public ReportText log(String name, String text, int maxChars, long totalBytes) {
        String t = tail(text == null ? "" : text, maxChars);
        String size = totalBytes >= 0 ? " of " + totalBytes + " bytes" : "";
        boolean cut = t.length() < (text == null ? 0 : text.length());
        section("Log: " + name + (cut ? " (last " + t.length() + " characters" + size + ")" : totalBytes >= 0 ? " (" + totalBytes + " bytes)" : ""));
        if (t.isEmpty()) {
            sb.append("(empty)\n");
        } else {
            sb.append(t);
            if (!t.endsWith("\n")) sb.append('\n');
        }
        return this;
    }

    /** The end of {@code text}, at most {@code max} characters, cut at a line start. */
    public static String tail(String text, int max) {
        if (text.length() <= max) return text;
        String t = text.substring(text.length() - max);
        int nl = t.indexOf('\n');
        return nl >= 0 && nl + 1 < t.length() ? t.substring(nl + 1) : t;
    }

    /** The whole report, redacted. */
    public String build() {
        return Redact.redact(sb.toString(), literals);
    }
}
