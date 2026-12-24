fn main() {
    println!("cargo::rustc-check-cfg=cfg(phone)");
    println!("cargo::rustc-cfg=phone");
    println!("cargo::rerun-if-changed=build.rs");
}
