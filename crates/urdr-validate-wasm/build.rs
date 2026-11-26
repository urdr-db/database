// The module's call stack, in its linear memory: 16 MiB instead of the
// linker's 1 MiB, so that stylesheets and queries nest calls as deep as
// their call limit (200) allows.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32") {
        println!("cargo:rustc-link-arg=-zstack-size=16777216");
    }
}
