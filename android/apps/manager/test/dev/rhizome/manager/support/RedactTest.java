package dev.rhizome.manager.support;

import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/**
 * Host test (plain java, run by scripts/build_apks.py): the manager's redaction gives the same
 * results as the CLI's for the shared vectors (args[0] = crates/cli/src/redact_vectors.txt),
 * and the report text format behaves.
 */
public final class RedactTest {
    private static int checks;

    private static void eq(String want, String got, String what) {
        checks++;
        if (!want.equals(got)) throw new AssertionError(what + "\n  want: " + want + "\n  got:  " + got);
    }

    private static void check(boolean ok, String what) {
        checks++;
        if (!ok) throw new AssertionError(what);
    }

    public static void main(String[] args) throws Exception {
        List<String> lines = Files.readAllLines(Paths.get(args[0]), StandardCharsets.UTF_8);
        String input = null;
        int vectors = 0;
        for (String l : lines) {
            if (l.startsWith("< ")) {
                input = l.substring(2);
            } else if (l.startsWith("> ")) {
                if (input == null) throw new AssertionError("> without <");
                String got = Redact.redact(input);
                eq(l.substring(2), got, "vector: " + input);
                eq(got, Redact.redact(got), "idempotent: " + input);
                input = null;
                vectors++;
            }
        }
        check(vectors >= 20, "vectors read: " + vectors);

        List<Redact.Literal> lits = new ArrayList<>(Arrays.asList(new Redact.Literal("R58M12345", "serial"),
                new Redact.Literal("jane", "user"), new Redact.Literal("ab", "x")));
        eq("dev <serial> C:\\Users\\<user>\\x ab\nip <ipv4>\n",
                Redact.redact("dev R58M12345 C:\\Users\\jane\\x ab\nip 8.8.8.8\n", lits), "literals");
        eq("ünïcode ssid=<redacted> <ipv4> ✓", Redact.redact("ünïcode ssid=Café 1.2.3.4 ✓"), "utf-8");

        eq("c\nd", ReportText.tail("a\nb\nc\nd", 4), "tail cuts at a line start");
        eq("a\nb", ReportText.tail("a\nb", 10), "tail keeps short text");
        String r = new ReportText("test", 0).section("Device").kv("Model", "Pixel").kv("Empty", "")
                .kv("Wi-Fi", "SSID: \"Home\"").log("daemon.log", "x\ny\nconnected 192.168.0.9\n", 1000, 24).build();
        check(r.startsWith("Rhizome bug report (format 1)\nCreated: 1970-01-01 00:00:00 UTC\nMade by: test\n"), r);
        check(r.contains("\n== Device ==\nModel: Pixel\nEmpty: -\nWi-Fi: SSID: \"<redacted>\"\n"), r);
        check(r.contains("\n== Log: daemon.log (24 bytes) ==\nx\ny\nconnected <ipv4>\n"), r);
        check(new ReportText("t", 0).log("crash.log", "", 10, -1).build().endsWith("== Log: crash.log ==\n(empty)\n"), "empty log");
        System.out.println("RedactTest: " + checks + " checks passed (" + vectors + " shared vectors)");
    }
}
