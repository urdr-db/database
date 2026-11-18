//! Generates the Ratatoskr message types from `spec/protocol/proto`.
//!
//! The schema is compiled with `protox` (a pure-Rust protobuf compiler), so no
//! `protoc` binary is needed on any platform. `prost-build` generates the
//! structs and `pbjson-build` the proto3 JSON mapping used by the shared test
//! vectors.

use std::error::Error;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn Error>> {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR")?);
    let proto_root = manifest.join("../../spec/protocol/proto");
    let proto = proto_root.join("urdr/ratatoskr/v1/ratatoskr.proto");
    println!("cargo:rerun-if-changed={}", proto.display());

    let fds = protox::compile([&proto], [&proto_root])?;
    let out = PathBuf::from(std::env::var("OUT_DIR")?);

    prost_build::Config::new()
        .out_dir(&out)
        .compile_fds(fds.clone())?;

    let mut bytes = Vec::new();
    prost::Message::encode(&fds, &mut bytes)?;
    pbjson_build::Builder::new()
        .register_descriptors(&bytes)?
        .out_dir(&out)
        .build(&[".urdr.ratatoskr.v1"])?;
    Ok(())
}
