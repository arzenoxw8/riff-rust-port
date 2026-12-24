fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(phone)");
    if std::env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let numbers = version.split(['.', '-']).take(3).collect::<Vec<_>>().join(",");
    let icon = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../packaging/icons/icon.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let script = format!(
        "1 ICON \"{}\"\n1 VERSIONINFO\nFILEVERSION {numbers},0\nPRODUCTVERSION {numbers},0\nFILEOS 0x40004\nFILETYPE 1\n{{\nBLOCK \"StringFileInfo\"\n{{\nBLOCK \"040904B0\"\n{{\nVALUE \"ProductName\", \"Riff\"\nVALUE \"FileDescription\", \"Riff\"\nVALUE \"FileVersion\", \"{version}\"\nVALUE \"ProductVersion\", \"{version}\"\nVALUE \"LegalCopyright\", \"rootscripts, arZenox\"\n}}\n}}\nBLOCK \"VarFileInfo\"\n{{\nVALUE \"Translation\", 0x409, 1200\n}}\n}}\n",
        icon.display().to_string().replace('\\', "/")
    );
    let file = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("riff.rc");
    std::fs::write(&file, script).unwrap();
    embed_resource::compile(&file, embed_resource::NONE).manifest_optional().unwrap();
}
