//! Builds the table of files the server hands to browsers: the web app (`web/`), the fonts and icons
//! the desktop app uses (`../app/fonts`, `../app/icons`), and the app icon. Everything is compiled
//! into the binary, so the container is one file.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let app = root.join("../app");
    let mut files: Vec<(String, PathBuf)> = Vec::new();

    collect(&root.join("web"), "", &mut files);
    for (folder, prefix) in [("fonts", "fonts/"), ("icons/ui", "icons/ui/"), ("icons/project", "icons/project/")] {
        collect(&app.join(folder), prefix, &mut files);
    }
    files.push(("icon.svg".into(), root.join("../packaging/io.github.bolaji927.OpenBoard.svg")));
    files.retain(|(name, _)| !name.ends_with(".txt") || name.ends_with("OFL.txt"));
    files.sort();

    for dir in ["web", "../app/fonts", "../app/icons", "../packaging"] {
        println!("cargo:rerun-if-changed={}", root.join(dir).display());
    }

    // The SF Symbol names projects store, mapped to the Lucide icon drawn for each.
    let map = std::fs::read_to_string(app.join("icons/project-map.txt")).unwrap();
    let mut json = String::from("{");
    for line in map.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')) {
        let mut parts = line.split_whitespace();
        if let (Some(sf), Some(lucide)) = (parts.next(), parts.next()) {
            if json.len() > 1 {
                json.push(',');
            }
            write!(json, "\"{sf}\":\"{lucide}\"").unwrap();
        }
    }
    json.push('}');
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::write(out.join("project-map.json"), &json).unwrap();
    println!("cargo:rerun-if-changed={}", app.join("icons/project-map.txt").display());

    let mut code = String::from("pub static ASSETS: &[Asset] = &[\n");
    for (name, path) in &files {
        let bytes = std::fs::read(path).unwrap();
        writeln!(
            code,
            "    Asset {{ path: {name:?}, mime: {:?}, etag: \"\\\"{:016x}\\\"\", bytes: include_bytes!({:?}) }},",
            mime(name),
            fnv(&bytes),
            path.canonicalize().unwrap().display().to_string()
        )
        .unwrap();
    }
    writeln!(
        code,
        "    Asset {{ path: \"icons/project-map.json\", mime: \"application/json\", etag: \"\\\"{:016x}\\\"\", bytes: include_bytes!(concat!(env!(\"OUT_DIR\"), \"/project-map.json\")) }},",
        fnv(json.as_bytes())
    )
    .unwrap();
    code.push_str("];\n");
    std::fs::write(out.join("assets.rs"), code).unwrap();
}

fn collect(dir: &Path, prefix: &str, files: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if path.is_dir() {
            collect(&path, &format!("{name}/"), files);
        } else if !name.starts_with('.') && !name.contains("/.") {
            files.push((name, path));
        }
    }
}

fn mime(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "webmanifest" => "application/manifest+json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ttf" => "font/ttf",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// FNV-1a, for ETags: the browser asks again and gets "not modified" until a file changes.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325u64, |hash, byte| (hash ^ *byte as u64).wrapping_mul(0x100000001b3))
}
