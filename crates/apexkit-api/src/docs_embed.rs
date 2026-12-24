use rust_embed::RustEmbed;

/// Documentation from `<repo-root>/docs/`, compiled into the binary so the `_docs`
/// collection can be seeded without the repository being present at runtime.
///
/// The whole folder is embedded (no `include-exclude` feature, which would change
/// Cargo.lock); `seed_docs` keeps only the `.md` files. The folder path is relative
/// to `crates/apexkit-api/Cargo.toml`, matching `Assets` in `api/site/assets.rs`.
#[derive(RustEmbed)]
#[folder = "../../docs/"]
pub struct EmbeddedDocs;
