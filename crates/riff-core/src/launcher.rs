#[cfg(target_os = "linux")]
use crate::paths::app_root;
use crate::paths::home;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::{env, fs, io};

#[cfg(target_os = "linux")]
fn installed_path() -> PathBuf {
    home().join(".local/share/applications/riff.desktop")
}

#[cfg(windows)]
fn installed_path() -> PathBuf {
    let base = env::var_os("APPDATA").map_or_else(|| home().join("AppData/Roaming"), PathBuf::from);
    base.join("Microsoft/Windows/Start Menu/Programs/Riff.lnk")
}

#[cfg(any(windows, target_os = "linux"))]
pub fn info() -> Value {
    let platform = if cfg!(windows) { "win32" } else { "linux" };
    json!({ "platform": platform, "canInstall": true, "installed": installed_path().exists(), "reason": "" })
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn info() -> Value {
    json!({ "platform": "darwin", "canInstall": false, "installed": false, "reason": "Not supported on this system" })
}

pub fn install() -> Value {
    match write_launcher() {
        Ok(path) => json!({ "ok": true, "success": true, "error": "", "path": path.to_string_lossy() }),
        Err(e) => json!({ "ok": false, "success": false, "error": e.to_string(), "path": "" }),
    }
}

pub fn refresh() {
    #[cfg(target_os = "linux")]
    if installed_path().exists() {
        let _ = write_launcher();
    }
}

#[cfg(target_os = "linux")]
fn quote(file: &Path) -> String {
    let mut out = String::from("\"");
    for c in file.to_string_lossy().chars() {
        match c {
            '"' | '`' | '$' | '\\' => out.extend(['\\', c]),
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(target_os = "linux")]
fn write_executable(path: &Path, text: &str) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, text)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
}

#[cfg(target_os = "linux")]
fn write_launcher() -> io::Result<PathBuf> {
    let image = env::var_os("APPIMAGE").map(PathBuf::from);
    if let Some(image) = &image {
        let bin = home().join(".local/bin");
        let link = bin.join("riff-appimage");
        let _ = fs::create_dir_all(&bin);
        let _ = fs::remove_file(&link);
        let _ = std::os::unix::fs::symlink(image, link);
    }
    let exe = match image {
        Some(image) => image,
        None => env::current_exe()?,
    };
    let icon_path = home().join(".local/share/icons/hicolor/512x512/apps/riff.png");
    let copied = icon_path.parent().map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::copy(app_root().join("assets/riff-rust.png"), &icon_path));
    let icon = copied.map_or_else(|_| "audio-x-generic".into(), |_| icon_path.to_string_lossy().into_owned());
    let text = format!(
        "[Desktop Entry]\nType=Application\nVersion=1.0\nName=Riff\nGenericName=Music Player\nComment=Riff - music player\n\
         Exec={} %U\nTryExec={}\nIcon={icon}\nTerminal=false\nCategories=AudioVideo;Audio;Player;Music;\n\
         StartupWMClass={}\nStartupNotify=true\n",
        quote(&exe),
        exe.display(),
        env::current_exe()?.file_name().unwrap_or_default().to_string_lossy()
    );
    let path = installed_path();
    path.parent().map_or(Ok(()), fs::create_dir_all)?;
    write_executable(&path, &text)?;
    let desktop = home().join("Desktop");
    if desktop.is_dir() {
        let _ = write_executable(&desktop.join("Riff.desktop"), &text);
    }
    if let Some(dir) = path.parent() {
        if let Ok(mut child) = std::process::Command::new("update-desktop-database").arg(dir).spawn() {
            std::thread::spawn(move || child.wait());
        }
    }
    Ok(path)
}

#[cfg(windows)]
fn write_launcher() -> io::Result<PathBuf> {
    let exe = env::current_exe()?;
    let menu = installed_path();
    let desktop = home().join("Desktop");
    let mut links = vec![menu.clone()];
    if desktop.is_dir() {
        links.push(desktop.join("Riff.lnk"));
    }
    menu.parent().map_or(Ok(()), fs::create_dir_all)?;
    let q = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let mut script = String::from("$w=New-Object -ComObject WScript.Shell;");
    for link in &links {
        script.push_str(&format!(
            "$s=$w.CreateShortcut('{}');$s.TargetPath='{}';$s.WorkingDirectory='{}';$s.Description='Riff - music player';$s.Save();",
            q(link),
            q(&exe),
            q(exe.parent().unwrap_or(Path::new("")))
        ));
    }
    let done = std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]).status()?;
    if done.success() { Ok(links.pop().unwrap_or(menu)) } else { Err(io::Error::other("Could not create the shortcut")) }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn write_launcher() -> io::Result<PathBuf> {
    Err(io::Error::other("Not supported on this system"))
}
