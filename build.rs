// Compiles the Daml-LF protobuf definitions (copied verbatim from
// github.com/digital-asset/canton, community/daml-lf/archive/src/main/protobuf)
// with protox, a pure-Rust protobuf compiler, so no `protoc` install is needed.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let files = ["proto/daml_lf.proto", "proto/daml_lf2.proto"];
    for f in files {
        println!("cargo:rerun-if-changed={f}");
    }
    let fds = protox::compile(files, ["proto"])?;
    prost_build::Config::new()
        // Lets `dar-audit raw` dump the decoded protobuf structures as JSON.
        .type_attribute(".", "#[derive(serde::Serialize)]")
        .compile_fds(fds)?;
    Ok(())
}
