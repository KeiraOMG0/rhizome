// Compiles proto/ into Rust types. Requires `protoc` on PATH or in $PROTOC.
fn main() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../proto");
    let file = root.join("adb_ultimate/v1/protocol.proto");
    println!("cargo:rerun-if-changed={}", file.display());
    prost_build::compile_protos(&[file], &[root]).expect("failed to compile protos (is protoc installed?)");
}
