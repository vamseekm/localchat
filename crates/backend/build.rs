use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Generates `$OUT_DIR/embedded_web.rs` containing `include_bytes!` entries for every compiled
/// GPUI WebAssembly asset under `../ui/dist`, or an empty slice when `index.html` has not been
/// built yet.
///
/// # Panics
/// Panics if Cargo's `CARGO_MANIFEST_DIR` or `OUT_DIR` environment variables are missing or if
/// writing `$OUT_DIR/embedded_web.rs` fails.
fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let dist_dir = manifest_dir.join("../ui/dist");

    println!("cargo:rerun-if-changed={}", dist_dir.display());

    // Collect built web assets only when trunk has produced an index.html bundle.
    let mut files = Vec::new();
    if dist_dir.join("index.html").is_file() {
        collect_files(&dist_dir, &dist_dir, &mut files);
        files.sort_by(|a, b| a.0.cmp(&b.0));
    }

    // Generate a static include_bytes! lookup table with per-file Cargo rerun directives.
    let mut generated = String::from("pub(crate) const EMBEDDED_WEB_ASSETS: &[(&str, &[u8])] = &[\n");
    for (rel_path, abs_path) in files {
        println!("cargo:rerun-if-changed={}", abs_path.display());
        let rel_escaped = format!("{rel_path:?}");
        let abs_str = abs_path
            .canonicalize()
            .unwrap_or(abs_path)
            .to_string_lossy()
            .into_owned();
        let abs_escaped = format!("{abs_str:?}");
        generated.push_str(&format!(
            "    ({rel_escaped}, include_bytes!({abs_escaped})),\n"
        ));
    }
    generated.push_str("];\n");

    // Emit the generated module into OUT_DIR for inclusion by web_assets.rs.
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("embedded_web.rs"), generated)
        .expect("failed to write embedded_web.rs");
}

/// Recursively collects regular files under `dir` as `(unix_relative_path, absolute_path)` pairs
/// rooted at `root`, silently skipping unreadable directories or entries.
fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    // Recurse into subdirectories and normalize relative paths to forward slashes for HTTP lookup.
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, out);
        } else if path.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            let rel_unix = rel.to_string_lossy().replace('\\', "/");
            out.push((rel_unix, path));
        }
    }
}
