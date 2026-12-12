//! `rhizome` CLI: the binary. Everything is in the library (src/lib.rs, crate `rhizome_cli`), so
//! the desktop app (crates/desktop) runs the very same command code (docs/DESKTOP.md).

fn main() -> std::process::ExitCode {
    rhizome_cli::main()
}
