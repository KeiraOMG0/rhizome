//! Built-in module: when `RHIZOME_EMBED_MODULE` names a module zip (the release workflow sets it
//! to the `rhizome-module-vX.Y.Z.zip` it built for the same version), that zip is compiled into
//! the CLI (and so into Rhizome Desktop), and `rhizome install-module` installs it without
//! downloading anything. Without the variable (local and CI builds) there is no built-in module
//! and install-module downloads from GitHub as before.

use std::path::PathBuf;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(rhizome_embedded_module)");
    println!("cargo::rerun-if-env-changed=RHIZOME_EMBED_MODULE");
    let Some(src) = std::env::var_os("RHIZOME_EMBED_MODULE").filter(|v| !v.is_empty()) else {
        return;
    };
    let src = PathBuf::from(src);
    println!("cargo::rerun-if-changed={}", src.display());
    let data = std::fs::read(&src).unwrap_or_else(|e| panic!("RHIZOME_EMBED_MODULE={}: {e}", src.display()));
    assert!(data.starts_with(b"PK\x03\x04"), "RHIZOME_EMBED_MODULE={}: not a zip", src.display());
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("module.zip");
    std::fs::write(&out, &data).expect("write OUT_DIR/module.zip");
    println!("cargo::rustc-cfg=rhizome_embedded_module");
}
