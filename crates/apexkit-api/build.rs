fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 1. Set protoc path for portable compilation. A protoc supplied by the
    // environment wins, so CI can install a pinned compiler instead of building
    // protobuf's C++ sources on every job (that build fails on Windows MSVC,
    // where abseil and protobuf disagree about the runtime library).
    if std::env::var_os("PROTOC").is_none() {
        unsafe {
            std::env::set_var("PROTOC", protobuf_src::protoc());
        }
    }

    // 2. Use the correct tonic-prost-build API
    tonic_prost_build::configure()
        .build_server(true)
        .build_client(true)
        .compile_protos(&["../../proto/replication.proto"], &["../../proto"])?;

    Ok(())
}
