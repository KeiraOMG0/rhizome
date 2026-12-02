//! Test helpers: a minimal binary AndroidManifest.xml writer and an "APK" (zip with the
//! manifest, an APK Signing Block holding a v2 signer certificate, central directory, EOCD).
//! Enough for the readers in this crate; nothing here is a valid installable APK.

pub enum Val {
    Str(String),
    Int(i32),
}

pub struct Attr {
    name: String,
    resid: u32,
    val: Val,
}

impl Attr {
    pub fn str(name: &str, resid: u32, v: &str) -> Attr {
        Attr { name: name.into(), resid, val: Val::Str(v.into()) }
    }
    pub fn int(name: &str, resid: u32, v: i32) -> Attr {
        Attr { name: name.into(), resid, val: Val::Int(v) }
    }
}

pub enum N {
    S(String, Vec<Attr>),
    E,
}

/// Nested chain: each element inside the previous one, all closed at the end.
pub fn axml(chain: &[(&str, Vec<Attr>)], utf8: bool) -> Vec<u8> {
    let mut nodes: Vec<N> = Vec::new();
    for (name, attrs) in chain {
        let attrs = attrs.iter().map(|a| Attr { name: a.name.clone(), resid: a.resid, val: match &a.val { Val::Str(s) => Val::Str(s.clone()), Val::Int(i) => Val::Int(*i) } }).collect();
        nodes.push(N::S(name.to_string(), attrs));
    }
    for _ in chain {
        nodes.push(N::E);
    }
    axml_nodes(&nodes, utf8)
}

fn meta(k: &str, v: &str) -> [N; 2] {
    [N::S("meta-data".into(), vec![Attr::str("name", 0x0101_0003, k), Attr::str("value", 0x0101_0024, v)]), N::E]
}

/// The example module's manifest shape (rhizome.module = 1 as a typed int, like aapt2).
pub fn module_manifest(pkg: &str, code: i32, name: &str, root: bool, utf8: bool) -> Vec<u8> {
    let mut n = vec![
        N::S("manifest".into(), vec![Attr::int("versionCode", 0x0101_021b, code), Attr::str("versionName", 0x0101_021c, name), Attr::str("package", 0, pkg)]),
        N::S("application".into(), vec![Attr::str("label", 0x0101_0001, "Example")]),
        N::S("meta-data".into(), vec![Attr::str("name", 0x0101_0003, "rhizome.module"), Attr::int("value", 0x0101_0024, 1)]),
        N::E,
    ];
    n.extend(meta("rhizome.module.name", "Example module"));
    n.extend(meta("rhizome.module.description", "Says hello."));
    if root {
        n.extend(meta("rhizome.module.worker", "dev.rhizome.example.RootWorker"));
        n.extend(meta("rhizome.module.operations", "hello"));
    }
    n.push(N::S("activity".into(), vec![]));
    n.extend(meta("inside-activity", "x"));
    n.push(N::E);
    n.push(N::E); // application
    n.extend(meta("outside", "y"));
    n.push(N::E); // manifest
    axml_nodes(&n, utf8)
}

fn w16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}
fn w32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}

pub fn axml_nodes(nodes: &[N], utf8: bool) -> Vec<u8> {
    // String pool: attribute names with resource ids first (aligned with the resource map).
    let mut pool: Vec<String> = Vec::new();
    let mut ids: Vec<u32> = Vec::new();
    for n in nodes {
        if let N::S(_, attrs) = n {
            for a in attrs {
                if a.resid != 0 && !pool.contains(&a.name) {
                    pool.push(a.name.clone());
                    ids.push(a.resid);
                }
            }
        }
    }
    let idx = |pool: &mut Vec<String>, s: &str| -> u32 {
        if let Some(i) = pool.iter().position(|p| p == s) {
            return i as u32;
        }
        pool.push(s.to_string());
        (pool.len() - 1) as u32
    };
    let mut body = Vec::new();
    let mut names = Vec::new();
    for n in nodes {
        match n {
            N::S(name, attrs) => {
                let ni = idx(&mut pool, name);
                names.push(ni);
                let mut c = Vec::new();
                w16(&mut c, 0x0102);
                w16(&mut c, 16);
                w32(&mut c, (36 + 20 * attrs.len()) as u32);
                w32(&mut c, 1);
                w32(&mut c, u32::MAX);
                w32(&mut c, u32::MAX);
                w32(&mut c, ni);
                w16(&mut c, 20);
                w16(&mut c, 20);
                w16(&mut c, attrs.len() as u16);
                w16(&mut c, 0);
                w16(&mut c, 0);
                w16(&mut c, 0);
                for a in attrs {
                    let an = idx(&mut pool, &a.name);
                    w32(&mut c, u32::MAX);
                    w32(&mut c, an);
                    match &a.val {
                        Val::Str(s) => {
                            let si = idx(&mut pool, s);
                            w32(&mut c, si);
                            w16(&mut c, 8);
                            c.push(0);
                            c.push(0x03);
                            w32(&mut c, si);
                        }
                        Val::Int(i) => {
                            w32(&mut c, u32::MAX);
                            w16(&mut c, 8);
                            c.push(0);
                            c.push(0x10);
                            w32(&mut c, *i as u32);
                        }
                    }
                }
                body.extend(c);
            }
            N::E => {
                let ni = names.pop().unwrap();
                w16(&mut body, 0x0103);
                w16(&mut body, 16);
                w32(&mut body, 24);
                w32(&mut body, 1);
                w32(&mut body, u32::MAX);
                w32(&mut body, u32::MAX);
                w32(&mut body, ni);
            }
        }
    }
    // string pool chunk
    let mut data = Vec::new();
    let mut offsets = Vec::new();
    for s in &pool {
        offsets.push(data.len() as u32);
        if utf8 {
            assert!(s.len() < 128);
            data.push(s.chars().count() as u8);
            data.push(s.len() as u8);
            data.extend_from_slice(s.as_bytes());
            data.push(0);
        } else {
            let u: Vec<u16> = s.encode_utf16().collect();
            w16(&mut data, u.len() as u16);
            for x in u {
                w16(&mut data, x);
            }
            w16(&mut data, 0);
        }
    }
    while data.len() % 4 != 0 {
        data.push(0);
    }
    let header = 28;
    let strings_start = header + 4 * pool.len();
    let mut sp = Vec::new();
    w16(&mut sp, 0x0001);
    w16(&mut sp, header as u16);
    w32(&mut sp, (strings_start + data.len()) as u32);
    w32(&mut sp, pool.len() as u32);
    w32(&mut sp, 0);
    w32(&mut sp, if utf8 { 0x100 } else { 0 });
    w32(&mut sp, strings_start as u32);
    w32(&mut sp, 0);
    for o in offsets {
        w32(&mut sp, o);
    }
    sp.extend(data);
    let mut rm = Vec::new();
    w16(&mut rm, 0x0180);
    w16(&mut rm, 8);
    w32(&mut rm, (8 + 4 * ids.len()) as u32);
    for i in ids {
        w32(&mut rm, i);
    }
    let mut out = Vec::new();
    w16(&mut out, 0x0003);
    w16(&mut out, 8);
    w32(&mut out, (8 + sp.len() + rm.len() + body.len()) as u32);
    out.extend(sp);
    out.extend(rm);
    out.extend(body);
    out
}

fn lpv(x: &[u8]) -> Vec<u8> {
    let mut v = (x.len() as u32).to_le_bytes().to_vec();
    v.extend_from_slice(x);
    v
}

/// A zip with `AndroidManifest.xml` (stored or deflated) and a v2 signing block naming `cert`.
pub fn apk(manifest: &[u8], cert: &[u8], deflate: bool) -> Vec<u8> {
    let (method, payload) = if deflate { (8u16, miniz_oxide::deflate::compress_to_vec(manifest, 6)) } else { (0u16, manifest.to_vec()) };
    let name = b"AndroidManifest.xml";
    let mut z = Vec::new();
    // local file header
    w32(&mut z, 0x0403_4b50);
    w16(&mut z, 20);
    w16(&mut z, 0);
    w16(&mut z, method);
    w32(&mut z, 0); // time + date
    w32(&mut z, 0); // crc (not checked)
    w32(&mut z, payload.len() as u32);
    w32(&mut z, manifest.len() as u32);
    w16(&mut z, name.len() as u16);
    w16(&mut z, 0);
    z.extend_from_slice(name);
    z.extend_from_slice(&payload);
    // APK Signing Block with one v2 pair
    let signed_data = [lpv(b"digests"), lpv(&lpv(cert)), lpv(b"attrs")].concat();
    let signer = [lpv(&signed_data), lpv(b"sigs"), lpv(b"pubkey")].concat();
    let value = lpv(&lpv(&signer));
    let mut pairs = ((value.len() + 4) as u64).to_le_bytes().to_vec();
    pairs.extend_from_slice(&0x7109_871au32.to_le_bytes());
    pairs.extend_from_slice(&value);
    let size = (pairs.len() + 24) as u64;
    z.extend_from_slice(&size.to_le_bytes());
    z.extend_from_slice(&pairs);
    z.extend_from_slice(&size.to_le_bytes());
    z.extend_from_slice(b"APK Sig Block 42");
    // central directory
    let cd = z.len() as u32;
    w32(&mut z, 0x0201_4b50);
    w16(&mut z, 20);
    w16(&mut z, 20);
    w16(&mut z, 0);
    w16(&mut z, method);
    w32(&mut z, 0);
    w32(&mut z, 0);
    w32(&mut z, payload.len() as u32);
    w32(&mut z, manifest.len() as u32);
    w16(&mut z, name.len() as u16);
    w16(&mut z, 0);
    w16(&mut z, 0);
    w16(&mut z, 0);
    w16(&mut z, 0);
    w32(&mut z, 0);
    w32(&mut z, 0); // local header offset
    z.extend_from_slice(name);
    let cd_size = z.len() as u32 - cd;
    // EOCD
    w32(&mut z, 0x0605_4b50);
    w16(&mut z, 0);
    w16(&mut z, 0);
    w16(&mut z, 1);
    w16(&mut z, 1);
    w32(&mut z, cd_size);
    w32(&mut z, cd);
    w16(&mut z, 0);
    z
}
