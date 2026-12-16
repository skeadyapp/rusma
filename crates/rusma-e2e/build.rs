use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    generate(&manifest, &out_dir, "e2e/schema.prisma", "generated.rs");
    generate(
        &manifest,
        &out_dir,
        "e2e/schema_pg.prisma",
        "generated_pg.rs",
    );
}

fn generate(manifest: &Path, out_dir: &Path, fixture: &str, output: &str) {
    let schema_path = manifest.join("../../tests/fixtures").join(fixture);
    println!("cargo:rerun-if-changed={}", schema_path.display());
    let source = fs::read_to_string(&schema_path).expect("read schema");
    let schema = rusma_schema::parse_and_validate(&source)
        .unwrap_or_else(|errors| panic!("schema errors in {fixture}: {errors:?}"));
    let options = rusma_codegen::Options::new().single_file(true);
    let files = rusma_codegen::generate(&schema, &options)
        .unwrap_or_else(|error| panic!("codegen error in {fixture}: {error}"));
    fs::write(out_dir.join(output), &files[0].1).expect("write generated code");
}
