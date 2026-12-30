// SPDX-License-Identifier: GPL-3.0-or-later

//! Embeds the provider icons found in `assets/providers/` at the root of the
//! repository. The directory is optional: when it is missing or empty the
//! applet is built without any embedded icon.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    println!("cargo:rerun-if-changed=i18n");
    let dir = manifest.join("../../assets/providers");
    // Re-run when a file is added to or removed from the directory, or when
    // the directory itself appears or disappears.
    println!("cargo:rerun-if-changed={}", dir.display());
    println!(
        "cargo:rerun-if-changed={}",
        manifest.join("../../assets").display()
    );

    let mut files: Vec<(String, PathBuf)> = fs::read_dir(&dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext == "svg"))
                .filter_map(|path| {
                    let slug = path.file_stem()?.to_str()?.to_string();
                    let path = path.canonicalize().ok()?;
                    Some((slug, path))
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort();

    let mut code = String::from(
        "/// Icons compiled into the binary: file name without extension, content.\n\
         pub const EMBEDDED: &[(&str, &[u8])] = &[\n",
    );
    for (slug, path) in &files {
        println!("cargo:rerun-if-changed={}", path.display());
        let _ = writeln!(
            code,
            "    ({slug:?}, include_bytes!({:?})),",
            path.display().to_string()
        );
    }
    code.push_str("];\n");

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR")).join("embedded_icons.rs");
    fs::write(out, code).expect("write embedded_icons.rs");
}
