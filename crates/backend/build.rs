use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Generates the asset table, or an empty table for a backend-only build.
///
/// # Errors
/// Returns an error if the build script cannot read or copy an asset or write the table.
///
/// # Panics
/// Panics if Cargo does not set its manifest and output directories.
fn main() -> io::Result<()> {
    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let dist_dir = manifest_dir.join("../../web/build");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    println!("cargo:rerun-if-changed={}", dist_dir.display());

    // A backend-only build can run before the first web build.
    let mut files = Vec::new();
    if dist_dir.join("index.html").try_exists()? {
        collect_files(&dist_dir, Path::new(""), &mut files)?;
        files.sort();
    }

    // Cargo can compile the table after another web build has replaced its hashed chunks.
    let mut generated =
        String::from("pub(crate) const EMBEDDED_WEB_ASSETS: &[(&str, &[u8])] = &[\n");
    for (index, relative) in files.into_iter().enumerate() {
        let source = dist_dir.join(&relative);
        let copy = out_dir.join(format!("web-asset-{index}"));
        fs::copy(&source, &copy)?;
        let url = relative.to_string_lossy().replace('\\', "/");
        generated.push_str(&format!("    ({url:?}, include_bytes!({copy:?})),\n"));
    }
    generated.push_str("];\n");
    fs::write(out_dir.join("embedded_web.rs"), generated)
}

/// Lists regular files in a build directory by their paths relative to the root.
///
/// # Errors
/// Returns an error if an entry cannot be read.
fn collect_files(root: &Path, dir: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(root.join(dir))? {
        let entry = entry?;
        let relative = dir.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            collect_files(root, &relative, files)?;
        } else if kind.is_file() {
            files.push(relative);
        }
    }
    Ok(())
}
