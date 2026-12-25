#[path = "src/build_info/input.rs"]
mod input;

use std::path::{Path, PathBuf};
use std::{env, fs};

fn main() {
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    println!("cargo:rerun-if-env-changed=OPENUT_RELEASE_TAG");
    println!("cargo:rerun-if-changed=src/build_info/input.rs");
    let version = env::var("CARGO_PKG_VERSION").expect("Cargo supplies its package version");
    let github_sha = env::var("GITHUB_SHA").ok();
    let release_tag = match env::var("OPENUT_RELEASE_TAG") {
        Ok(tag) => Some(tag),
        Err(env::VarError::NotPresent) => None,
        Err(env::VarError::NotUnicode(_)) => fail("OPENUT_RELEASE_TAG must be Unicode"),
    };
    let info =
        input::BuildInfo::from_environment(&version, github_sha.as_deref(), release_tag.as_deref())
            .unwrap_or_else(|error| fail(&error.to_string()));
    println!("cargo:rustc-env=OPENUT_BUILD_COMMIT={}", info.commit);
    println!("cargo:rustc-env=OPENUT_BUILD_KIND={}", info.kind.label());

    generate_text();

    println!("cargo:rerun-if-changed=docs/design/ui/icons/openut.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("docs/design/ui/icons/openut.ico")
            .compile_for("openut")
            .unwrap_or_else(|error| fail(&format!("could not embed the OpenUT icon: {error}")));
    }
}

/// Write the functions of `src/language.rs` and `src/text.rs`, or stop the build
/// with every mistake in the wording files.
fn generate_text() {
    println!("cargo:rerun-if-changed={}", openut_text::TEXT_DIR);
    let catalog = openut_text::Catalog::read_current(Path::new(openut_text::TEXT_DIR))
        .unwrap_or_else(|problems| fail(&format!("{}:\n{problems}", openut_text::TEXT_DIR)));
    let generated = openut_text::generate(&catalog);
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo supplies the output directory"));
    for (name, source) in [
        ("language.rs", generated.language),
        ("text.rs", generated.text),
    ] {
        fs::write(out.join(name), source)
            .unwrap_or_else(|error| fail(&format!("could not write {name}: {error}")));
    }
}

fn fail(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(1)
}
