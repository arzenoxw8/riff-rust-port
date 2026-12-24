#[cfg(not(target_os = "android"))]
fn main() {
    gpui_platform::application().with_assets(riff_android::Assets).run(riff_android::start);
}

#[cfg(target_os = "android")]
fn main() {}
