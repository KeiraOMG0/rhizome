package dev.rhizome.manager.support;

import java.util.ArrayList;
import java.util.List;

/**
 * Redaction pass of the bug report (docs/ONBOARDING.md "Redaction"): Wi-Fi SSIDs/BSSIDs,
 * IPv4/IPv6 and MAC addresses, e-mail addresses, account names, serial numbers and phone
 * identifiers, plus caller-given literals.
 *
 * A line-for-line port of the CLI's {@code crates/cli/src/redact.rs}; both are tested against
 * {@code crates/cli/src/redact_vectors.txt}, so the manager and {@code rhizome report} redact
 * the same way. Pure Java (no Android classes): tested on the build computer. Best effort,
 * not a guarantee: the report asks the user to read it before sharing.
 */
public final class Redact {
    private Redact() {}

    /** Keys whose value becomes {@code <redacted>} (ASCII case-insensitive, whole word). */
    static final String[] KEYS = {
            "ssid", "bssid", "wifi_ssid", "ro.serialno", "ro.boot.serialno", "serialno", "serial",
            "serial_number", "imei", "meid", "iccid", "imsi", "msisdn", "phone_number", "account_name",
            "accountname", "user_name", "username",
    };

    /** A literal to replace by {@code <label>}. */
    public static final class Literal {
        final String value;
        final String label;

        public Literal(String value, String label) {
            this.value = value == null ? "" : value.trim();
            this.label = label;
        }
    }

    public static String redact(String text) {
        return redact(text, new ArrayList<>());
    }

    /** Literals shorter than 4 characters are ignored (too likely to hit something else). */
    public static String redact(String text, List<Literal> literals) {
        String s = text;
        List<Literal> lits = new ArrayList<>();
        for (Literal l : literals) if (l.value.length() >= 4) lits.add(l);
        lits.sort((x, y) -> Integer.compare(y.value.length(), x.value.length()));
        for (Literal l : lits) s = s.replace(l.value, "<" + l.label + ">");
        s = keyValues(s);
        s = emails(s);
        s = macs(s);
        s = ipv6(s);
        return ipv4(s);
    }

    private static boolean isAlnum(char c) {
        return c < 128 && Character.isLetterOrDigit(c);
    }

    private static boolean isWord(char c) {
        return isAlnum(c) || c == '_';
    }

    private static boolean isHex(char c) {
        return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
    }

    private static boolean isDigit(char c) {
        return c >= '0' && c <= '9';
    }

    private static boolean isSpace(char c) {
        return c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == '\f';
    }

    private static String keyValues(String s) {
        StringBuilder out = new StringBuilder(s.length());
        int last = 0;
        int i = 0;
        int n = s.length();
        while (i < n) {
            if (i > 0 && (isWord(s.charAt(i - 1)) || s.charAt(i - 1) == '.')) {
                i++;
                continue;
            }
            String key = null;
            for (String k : KEYS) {
                int e = i + k.length();
                if (e <= n && s.regionMatches(true, i, k, 0, k.length())
                        && (e == n || !(isWord(s.charAt(e)) || s.charAt(e) == '.'))) {
                    key = k;
                    break;
                }
            }
            if (key == null) {
                i++;
                continue;
            }
            int j = i + key.length();
            if (j < n && (s.charAt(j) == '"' || s.charAt(j) == ']' || s.charAt(j) == '\'')) j++;
            while (j < n && (s.charAt(j) == ' ' || s.charAt(j) == '\t')) j++;
            if (j >= n || (s.charAt(j) != ':' && s.charAt(j) != '=')) {
                i++;
                continue;
            }
            j++;
            while (j < n && (s.charAt(j) == ' ' || s.charAt(j) == '\t')) j++;
            char close = 0;
            if (j < n) {
                char c = s.charAt(j);
                if (c == '"') close = '"';
                else if (c == '\'') close = '\'';
                else if (c == '[') close = ']';
            }
            if (close != 0) j++;
            int start = j;
            int end = j;
            if (close != 0) {
                while (end < n && s.charAt(end) != close && s.charAt(end) != '\n') end++;
            } else {
                while (end < n && !isSpace(s.charAt(end)) && ",;}){]\"'".indexOf(s.charAt(end)) < 0) end++;
            }
            if (end > start && s.charAt(start) != '<') {
                out.append(s, last, start).append("<redacted>");
                last = end;
            }
            i = Math.max(end, i + 1);
        }
        out.append(s, last, n);
        return out.toString();
    }

    private static boolean emailLocal(char c) {
        return isAlnum(c) || "._%+-".indexOf(c) >= 0;
    }

    private static boolean emailDomain(char c) {
        return isAlnum(c) || c == '.' || c == '-';
    }

    private static String emails(String s) {
        StringBuilder out = new StringBuilder(s.length());
        int last = 0;
        int i = 0;
        int n = s.length();
        while (i < n) {
            if (s.charAt(i) != '@') {
                i++;
                continue;
            }
            int l = i;
            while (l > last && emailLocal(s.charAt(l - 1))) l--;
            int r = i + 1;
            while (r < n && emailDomain(s.charAt(r))) r++;
            while (r > i + 1 && s.charAt(r - 1) == '.') r--;
            String domain = s.substring(i + 1, r);
            int dot = domain.lastIndexOf('.');
            boolean tldOk = false;
            if (dot > 0) {
                String tld = domain.substring(dot + 1);
                tldOk = tld.length() >= 2;
                for (int k = 0; k < tld.length(); k++) {
                    char c = tld.charAt(k);
                    if (!((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z'))) tldOk = false;
                }
            }
            if (l < i && tldOk) {
                out.append(s, last, l).append("<email>");
                last = r;
                i = r;
            } else {
                i++;
            }
        }
        out.append(s, last, n);
        return out.toString();
    }

    private static String macs(String s) {
        StringBuilder out = new StringBuilder(s.length());
        int last = 0;
        int i = 0;
        int n = s.length();
        while (i + 17 <= n) {
            boolean leftOk = i == 0 || !(isAlnum(s.charAt(i - 1)) || s.charAt(i - 1) == ':');
            boolean rightOk = i + 17 == n || !(isAlnum(s.charAt(i + 17)) || s.charAt(i + 17) == ':');
            boolean shape = true;
            for (int k = 0; k < 17 && shape; k++) {
                char c = s.charAt(i + k);
                shape = k % 3 == 2 ? c == ':' : isHex(c);
            }
            if (leftOk && rightOk && shape) {
                String m = s.substring(i, i + 17);
                if (!m.equals("00:00:00:00:00:00") && !m.equals("02:00:00:00:00:00")) {
                    out.append(s, last, i).append("<mac>");
                    last = i + 17;
                }
                i += 17;
            } else {
                i++;
            }
        }
        out.append(s, last, n);
        return out.toString();
    }

    private static String ipv6(String s) {
        StringBuilder out = new StringBuilder(s.length());
        int last = 0;
        int i = 0;
        int n = s.length();
        while (i < n) {
            if (!(isHex(s.charAt(i)) || s.charAt(i) == ':')) {
                i++;
                continue;
            }
            int start = i;
            int end = i;
            while (end < n && (isHex(s.charAt(end)) || s.charAt(end) == ':')) end++;
            i = end;
            boolean leftOk = start == 0 || !(isWord(s.charAt(start - 1)) || s.charAt(start - 1) == '.');
            boolean rightOk = end == n || !isWord(s.charAt(end));
            if (!(leftOk && rightOk)) continue;
            String run = s.substring(start, end);
            int colons = 0;
            boolean hex = false;
            for (int k = 0; k < run.length(); k++) {
                if (run.charAt(k) == ':') colons++;
                else hex = true;
            }
            boolean groupsOk = true;
            for (String g : run.split(":", -1)) if (g.length() > 4) groupsOk = false;
            boolean looks = colons >= 2 && (run.contains("::") || colons == 7) && !run.contains(":::") && groupsOk && hex;
            if (looks && !run.equals("::1")) {
                out.append(s, last, start).append("<ipv6>");
                last = end;
            }
        }
        out.append(s, last, n);
        return out.toString();
    }

    private static String ipv4(String s) {
        StringBuilder out = new StringBuilder(s.length());
        int last = 0;
        int i = 0;
        int n = s.length();
        while (i < n) {
            if (!isDigit(s.charAt(i))) {
                i++;
                continue;
            }
            int start = i;
            int end = i;
            while (end < n && (isDigit(s.charAt(end)) || s.charAt(end) == '.')) end++;
            i = end;
            int e = end;
            while (e > start && s.charAt(e - 1) == '.') e--;
            boolean leftOk = start == 0 || !(isWord(s.charAt(start - 1)) || s.charAt(start - 1) == '.');
            boolean rightOk = e == n || !(isWord(s.charAt(e)) || (s.charAt(e) == '.' && e + 1 < n && isDigit(s.charAt(e + 1))));
            if (!(leftOk && rightOk)) continue;
            String run = s.substring(start, e);
            String[] parts = run.split("\\.", -1);
            boolean quad = parts.length == 4;
            for (String p : parts) {
                if (p.isEmpty() || p.length() > 3) {
                    quad = false;
                } else if (Integer.parseInt(p) > 255) {
                    quad = false;
                }
            }
            boolean keep = run.startsWith("127.") || run.startsWith("255.") || run.equals("0.0.0.0");
            if (quad && !keep) {
                out.append(s, last, start).append("<ipv4>");
                last = e;
            }
        }
        out.append(s, last, n);
        return out.toString();
    }
}
