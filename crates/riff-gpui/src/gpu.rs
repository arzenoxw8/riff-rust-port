use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

static CHOSE: AtomicBool = AtomicBool::new(false);

const SELECT: &str = "VK_LOADER_DRIVERS_SELECT";
const EGL: &str = "__EGL_VENDOR_LIBRARY_FILENAMES";
const CHOSEN: [&str; 7] = [SELECT, EGL, "VK_LOADER_DRIVERS_DISABLE", "VK_DRIVER_FILES", "VK_ICD_FILENAMES", "LIBGL_ALWAYS_SOFTWARE", "GPUI_DEVICE_ID"];

fn driver(root: &Path) -> Option<&'static str> {
    let mut found: Vec<_> = fs::read_dir(root).ok()?.flatten().filter_map(|e| fs::read_to_string(e.path().join("device/vendor")).ok()).collect();
    found.retain(|vendor| vendor.trim() != "0x10de");
    match found.iter().map(|v| v.trim()).collect::<std::collections::HashSet<_>>().into_iter().collect::<Vec<_>>()[..] {
        ["0x8086"] => Some("*intel*"),
        ["0x1002"] => Some("*radeon*"),
        _ => None,
    }
}

fn draws() -> Option<bool> {
    use ash::vk;
    unsafe {
        let entry = ash::Entry::load().ok()?;
        let instance = entry.create_instance(&vk::InstanceCreateInfo::default(), None).ok()?;
        let cards = instance.enumerate_physical_devices().unwrap_or_default();
        let real = cards.iter().any(|card| {
            instance.get_physical_device_properties(*card).device_type != vk::PhysicalDeviceType::CPU
                && instance.get_physical_device_queue_family_properties(*card).iter().any(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS))
        });
        instance.destroy_instance(None);
        Some(real)
    }
}

pub fn load_one_driver() {
    if CHOSEN.iter().any(|name| std::env::var_os(name).is_some()) {
        return;
    }
    let Some(driver) = driver(Path::new("/sys/class/drm")) else { return };
    unsafe { std::env::set_var(SELECT, driver) };
    if draws() == Some(true) {
        unsafe { std::env::set_var(EGL, "/dev/null") };
        CHOSE.store(true, Ordering::Relaxed);
    } else {
        unsafe { std::env::remove_var(SELECT) };
    }
}

pub fn forget_choice() {
    if !CHOSE.swap(false, Ordering::Relaxed) {
        return;
    }
    for name in [SELECT, EGL] {
        unsafe { std::env::remove_var(name) };
    }
}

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
        assert_eq!((pick(&root), driver(&root)), (None, Some("*intel*")));
        card("card0", "0x10de\n", "0x1d16\n");
        assert_eq!(pick(&root).as_deref(), Some("8a56"));
        assert_eq!(driver(&root), Some("*intel*"));
        card("card2", "0x1002\n", "0x73bf\n");
        assert_eq!(driver(&root), None);
        fs::remove_dir_all(&root).unwrap();
    }
}
