//! Redaction pass of the bug report (`rhizome report`, docs/ONBOARDING.md "Redaction").
//!
//! Removes what identifies a person, a network or a device before a report is shared: Wi-Fi
//! SSIDs/BSSIDs, IPv4/IPv6 and MAC addresses, e-mail addresses, account names, serial numbers
//! and phone identifiers (IMEI, ICCID, ...), plus caller-given literals (the adb serial, the
//! host user name). Hand-written scanners, no regex: the manager app has a line-for-line Java
//! port (`android/apps/manager/src/dev/rhizome/manager/support/Redact.java`) and both are
//! checked against the same vectors (`redact_vectors.txt`), so a report looks the same
//! whichever side made it.
//!
//! It is a best-effort filter, not a guarantee: the report tells the user to read it first.

/// Keys whose value is replaced by `<redacted>` in `key: value`, `key=value`, `"key":"value"`
/// and `[key]: [value]` forms (ASCII case-insensitive, whole word).
pub const KEYS: &[&str] = &[
    "ssid",
    "bssid",
    "wifi_ssid",
    "ro.serialno",
    "ro.boot.serialno",
    "serialno",
    "serial",
    "serial_number",
    "imei",
    "meid",
    "iccid",
    "imsi",
    "msisdn",
    "phone_number",
    "account_name",
    "accountname",
    "user_name",
    "username",
];

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

fn is_hex(c: u8) -> bool {
    c.is_ascii_hexdigit()
}

/// Redacts `text`. `literals` are `(value, label)` pairs replaced first (values shorter than 4
/// characters are ignored: too likely to hit something else).
pub fn redact(text: &str, literals: &[(String, &str)]) -> String {
    let mut s = text.to_string();
    let mut lits: Vec<&(String, &str)> = literals.iter().filter(|(v, _)| v.trim().len() >= 4).collect();
    lits.sort_by_key(|(v, _)| std::cmp::Reverse(v.len()));
    for (v, label) in lits {
        s = s.replace(v.trim(), &format!("<{label}>"));
    }
    let s = key_values(&s);
    let s = emails(&s);
    let s = macs(&s);
    let s = ipv6(&s);
    ipv4(&s)
}

/// Replaces the values of [`KEYS`].
fn key_values(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut last = 0; // copied up to here
    let mut i = 0;
    while i < b.len() {
        if i > 0 && (is_word(b[i - 1]) || b[i - 1] == b'.') {
            i += 1;
            continue;
        }
        // The key must end at a word boundary ("serial" does not match "serialno" or "serials").
        let ends = |k: &&&str| {
            let e = i + k.len();
            b.len() >= e && b[i..e].eq_ignore_ascii_case(k.as_bytes()) && (e == b.len() || !(is_word(b[e]) || b[e] == b'.'))
        };
        let Some(key) = KEYS.iter().find(ends) else {
            i += 1;
            continue;
        };
        let mut j = i + key.len();
        if j < b.len() && (b[j] == b'"' || b[j] == b']' || b[j] == b'\'') {
            j += 1;
        }
        while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
            j += 1;
        }
        if j >= b.len() || (b[j] != b':' && b[j] != b'=') {
            i += 1;
            continue;
        }
        j += 1;
        while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
            j += 1;
        }
        let close = match b.get(j) {
            Some(b'"') => Some(b'"'),
            Some(b'\'') => Some(b'\''),
            Some(b'[') => Some(b']'),
            _ => None,
        };
        if close.is_some() {
            j += 1;
        }
        let start = j;
        let mut end = j;
        match close {
            Some(c) => {
                while end < b.len() && b[end] != c && b[end] != b'\n' {
                    end += 1;
                }
            }
            None => {
                while end < b.len() && !b[end].is_ascii_whitespace() && !b",;}){]\"'".contains(&b[end]) {
                    end += 1;
                }
            }
        }
        if end > start && b[start] != b'<' {
            out.push_str(&s[last..start]);
            out.push_str("<redacted>");
            last = end;
        }
        i = end.max(i + 1);
    }
    out.push_str(&s[last..]);
    out
}

fn email_local(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"._%+-".contains(&c)
}

fn email_domain(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'.' || c == b'-'
}

/// `local@domain.tld` -> `<email>`.
fn emails(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'@' {
            i += 1;
            continue;
        }
        let mut l = i;
        while l > last && email_local(b[l - 1]) {
            l -= 1;
        }
        let mut r = i + 1;
        while r < b.len() && email_domain(b[r]) {
            r += 1;
        }
        while r > i + 1 && b[r - 1] == b'.' {
            r -= 1;
        }
        let domain = &s[i + 1..r];
        let tld_ok = domain.rsplit_once('.').is_some_and(|(host, tld)| !host.is_empty() && tld.len() >= 2 && tld.bytes().all(|c| c.is_ascii_alphabetic()));
        if l < i && tld_ok {
            out.push_str(&s[last..l]);
            out.push_str("<email>");
            last = r;
            i = r;
        } else {
            i += 1;
        }
    }
    out.push_str(&s[last..]);
    out
}

/// `aa:bb:cc:dd:ee:ff` -> `<mac>` (the all-zero and Android's `02:00:00:00:00:00` placeholder stay).
fn macs(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    let mut i = 0;
    while i + 17 <= b.len() {
        let left_ok = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b':');
        let right_ok = i + 17 == b.len() || !(b[i + 17].is_ascii_alphanumeric() || b[i + 17] == b':');
        let shape = (0..17).all(|k| if k % 3 == 2 { b[i + k] == b':' } else { is_hex(b[i + k]) });
        if left_ok && right_ok && shape {
            let m = &s[i..i + 17];
            if m != "00:00:00:00:00:00" && m != "02:00:00:00:00:00" {
                out.push_str(&s[last..i]);
                out.push_str("<mac>");
                last = i + 17;
            }
            i += 17;
        } else {
            i += 1;
        }
    }
    out.push_str(&s[last..]);
    out
}

/// Runs of hex digits and colons with `::` or 7 colons -> `<ipv6>` (`::1` and `::` stay).
fn ipv6(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    let mut i = 0;
    while i < b.len() {
        if !(is_hex(b[i]) || b[i] == b':') {
            i += 1;
            continue;
        }
        let start = i;
        let mut end = i;
        while end < b.len() && (is_hex(b[end]) || b[end] == b':') {
            end += 1;
        }
        i = end;
        let left_ok = start == 0 || !(is_word(b[start - 1]) || b[start - 1] == b'.');
        let right_ok = end == b.len() || !is_word(b[end]);
        if !(left_ok && right_ok) {
            continue;
        }
        let run = &s[start..end];
        let colons = run.bytes().filter(|&c| c == b':').count();
        let groups_ok = run.split(':').all(|g| g.len() <= 4);
        let looks = colons >= 2 && (run.contains("::") || colons == 7) && !run.contains(":::") && groups_ok && run.bytes().any(is_hex);
        if looks && run != "::1" {
            out.push_str(&s[last..start]);
            out.push_str("<ipv6>");
            last = end;
        }
    }
    out.push_str(&s[last..]);
    out
}

/// Dotted quads -> `<ipv4>` (127.x, 0.0.0.0 and 255.x netmasks stay).
fn ipv4(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        let mut end = i;
        while end < b.len() && (b[end].is_ascii_digit() || b[end] == b'.') {
            end += 1;
        }
        i = end;
        let mut e = end;
        while e > start && b[e - 1] == b'.' {
            e -= 1;
        }
        let left_ok = start == 0 || !(is_word(b[start - 1]) || b[start - 1] == b'.');
        let right_ok = e == b.len() || !(is_word(b[e]) || (b[e] == b'.' && e + 1 < b.len() && b[e + 1].is_ascii_digit()));
        if !(left_ok && right_ok) {
            continue;
        }
        let run = &s[start..e];
        let parts: Vec<&str> = run.split('.').collect();
        let quad = parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.len() <= 3 && p.parse::<u16>().is_ok_and(|n| n <= 255));
        let keep = run.starts_with("127.") || run.starts_with("255.") || run == "0.0.0.0";
        if quad && !keep {
            out.push_str(&s[last..start]);
            out.push_str("<ipv4>");
            last = e;
        }
    }
    out.push_str(&s[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `(input, expected)` pairs from the shared vectors file.
    pub fn vectors() -> Vec<(String, String)> {
        let mut v = Vec::new();
        let mut input: Option<String> = None;
        for line in include_str!("redact_vectors.txt").lines() {
            if let Some(i) = line.strip_prefix("< ") {
                input = Some(i.to_string());
            } else if let Some(o) = line.strip_prefix("> ") {
                v.push((input.take().expect("> without <"), o.to_string()));
            }
        }
        v
    }

    #[test]
    fn shared_vectors() {
        let v = vectors();
        assert!(v.len() >= 20);
        for (i, o) in v {
            assert_eq!(redact(&i, &[]), o, "input: {i}");
        }
    }

    #[test]
    fn literals_and_multiline() {
        let lits = vec![("R58M12345".to_string(), "serial"), ("jane".to_string(), "user"), ("ab".to_string(), "x")];
        let r = redact("dev R58M12345 C:\\Users\\jane\\x ab\nip 8.8.8.8\n", &lits);
        assert_eq!(r, "dev <serial> C:\\Users\\<user>\\x ab\nip <ipv4>\n");
    }

    #[test]
    fn idempotent_and_utf8_safe() {
        for (i, _) in vectors() {
            let once = redact(&i, &[]);
            assert_eq!(redact(&once, &[]), once);
        }
        assert_eq!(redact("ünïcode ssid=Café 1.2.3.4 ✓", &[]), "ünïcode ssid=<redacted> <ipv4> ✓");
    }
}
