use std::fmt::Write;
use std::path::PathBuf;

fn main() {
    // Cupertino is Slint's macOS-style widget look: text fields, switches, sliders and scroll bars
    // match the original Mac app. Everything else is drawn by OpenBoard's own components.
    let config = slint_build::CompilerConfiguration::new().with_style("cupertino".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("Slint UI failed to compile");

    // Project icons: the Mac app stores SF Symbol names, so data moves between the two apps as it is.
    // Each name maps to a Lucide icon, embedded in the binary.
    let map = std::fs::read_to_string("icons/project-map.txt").unwrap();
    let mut code =
        String::from("/// (SF Symbol name, Lucide name, SVG)\npub static PROJECT_ICONS: &[(&str, &str, &[u8])] = &[\n");
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    for line in map.lines().filter(|line| !line.trim().is_empty()) {
        let (sf, lucide) = line.split_once(' ').unwrap();
        let path = root.join("icons/project").join(format!("{lucide}.svg"));
        writeln!(code, "    ({sf:?}, {lucide:?}, include_bytes!({:?})),", path.display().to_string()).unwrap();
    }
    code.push_str("];\n");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("project_icons.rs");
    std::fs::write(out, code).unwrap();
    println!("cargo:rerun-if-changed=icons/project-map.txt");
    println!("cargo:rerun-if-changed=ui");

    // The icon Windows shows for OpenBoard.exe in Explorer and the taskbar.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=../packaging/windows/OpenBoard.ico");
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("../packaging/windows/OpenBoard.ico")
            .set("ProductName", "OpenBoard")
            .set("FileDescription", "OpenBoard")
            .set("LegalCopyright", "MIT License");
        resource.compile().expect("Windows resources failed to compile");
    }
}
