use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

const HIDDEN: &str = "RIFF_HIDDEN_GPU";
const PRELOAD: &str = "LD_PRELOAD";
const ORIGINAL: &str = "RIFF_ORIGINAL_PRELOAD";
const NVIDIA: &str = "0x10de";

fn nvidia_nodes(drm: &Path) -> Option<Vec<String>> {
    let (mut nvidia, mut other_is_primary) = (Vec::new(), false);
    for node in fs::read_dir(drm).ok()?.flatten() {
        let name = node.file_name().to_string_lossy().into_owned();
        let read = |file: &str| fs::read_to_string(node.path().join("device").join(file)).unwrap_or_default();
        let is_card = name.strip_prefix("card").is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()));
        let is_render = name.starts_with("renderD");
        if !is_card && !is_render {
            continue;
        }
        if read("vendor").trim() == NVIDIA {
            nvidia.push(format!("/dev/dri/{name}"));
        } else if is_render && read("boot_vga").trim() == "1" {
            other_is_primary = true;
        }
    }
    nvidia.sort();
    (other_is_primary && !nvidia.is_empty()).then_some(nvidia)
}

fn library() -> Option<PathBuf> {
    let exe = env::current_exe().ok()?;
    let dir = exe.parent()?;
    ["../lib/riff-player/libriff-gpu.so", "libriff-gpu.so"].iter().find_map(|p| dir.join(p).canonicalize().ok())
}

pub fn avoid_nvidia() {
    if env::var_os(HIDDEN).is_some() {
        return;
    }
    let Some(nodes) = nvidia_nodes(Path::new("/sys/class/drm")) else { return };
    let (Some(library), Ok(exe)) = (library(), env::current_exe()) else { return };
    let mut preload = OsString::from(library);
    let mut command = Command::new(exe);
    if let Some(original) = env::var_os(PRELOAD).filter(|v| !v.is_empty()) {
        preload.push(":");
        preload.push(&original);
        command.env(ORIGINAL, original);
    }
    let error = command.args(env::args_os().skip(1)).env(HIDDEN, nodes.join(":")).env(PRELOAD, preload).exec();
    eprintln!("Riff could not restart without the NVIDIA card: {error}");
}

pub fn restore(command: &mut Command) {
    if env::var_os(HIDDEN).is_none() {
        return;
    }
    match env::var_os(ORIGINAL) {
        Some(original) => command.env(PRELOAD, original),
        None => command.env_remove(PRELOAD),
    };
    command.env_remove(HIDDEN).env_remove(ORIGINAL);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(root: &Path, names: [&str; 2], vendor: &str, primary: bool) {
        for name in names {
            let device = root.join(name).join("device");
            fs::create_dir_all(&device).unwrap();
            fs::write(device.join("vendor"), format!("{vendor}\n")).unwrap();
            if primary {
                fs::write(device.join("boot_vga"), "1\n").unwrap();
            }
        }
    }

    #[test]
    fn nvidia_is_hidden_only_beside_a_primary_card() {
        let root = env::temp_dir().join(format!("riff-gpu-{}", std::process::id()));
        card(&root, ["card2", "renderD129"], NVIDIA, false);
        assert_eq!(nvidia_nodes(&root), None);
        card(&root, ["card1", "renderD128"], "0x8086", false);
        assert_eq!(nvidia_nodes(&root), None);
        card(&root, ["card1", "renderD128"], "0x8086", true);
        assert_eq!(nvidia_nodes(&root), Some(vec!["/dev/dri/card2".into(), "/dev/dri/renderD129".into()]));
        fs::remove_dir_all(root).unwrap();
    }
}
