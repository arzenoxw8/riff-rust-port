use std::fs;
use std::path::Path;

fn pick(root: &Path) -> Option<String> {
    let read = |path: &Path| fs::read_to_string(path).ok().map(|s| s.trim().trim_start_matches("0x").to_lowercase());
    let mut cards: Vec<_> = fs::read_dir(root).ok()?.flatten().map(|e| e.path()).filter(|p| p.join("device/vendor").exists()).collect();
    cards.sort();
    let known: Vec<_> = cards.iter().filter_map(|c| Some((read(&c.join("device/vendor"))?, read(&c.join("device/device"))?))).collect();
    let nvidia = known.iter().any(|(vendor, _)| vendor == "10de");
    known.into_iter().find(|(vendor, _)| nvidia && vendor != "10de").map(|(_, device)| device)
}

pub fn avoid_nvidia() {
    if std::env::var_os("GPUI_DEVICE_ID").is_none()
        && let Some(device) = pick(Path::new("/sys/class/drm"))
    {
        unsafe { std::env::set_var("GPUI_DEVICE_ID", device) };
        if std::env::var_os("VK_LOADER_DRIVERS_DISABLE").is_none() {
            unsafe { std::env::set_var("VK_LOADER_DRIVERS_DISABLE", "*nouveau*,*nvidia*") };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_other_card_only_when_nvidia_is_there() {
        let root = std::env::temp_dir().join(format!("riff-gpu-{}", std::process::id()));
        let card = |name: &str, vendor: &str, device: &str| {
            let dir = root.join(name).join("device");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("vendor"), vendor).unwrap();
            fs::write(dir.join("device"), device).unwrap();
        };
        card("card1", "0x8086\n", "0x8A56\n");
        assert_eq!(pick(&root), None);
        card("card0", "0x10de\n", "0x1d16\n");
        assert_eq!(pick(&root).as_deref(), Some("8a56"));
        fs::remove_dir_all(&root).unwrap();
    }
}
