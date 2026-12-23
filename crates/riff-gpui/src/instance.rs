use crate::desktop::{Ask, ask};
use riff_core::paths::{startup_flag, user_data_dir};
use std::fs::{self, File};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::OnceLock;

static LOCK: OnceLock<File> = OnceLock::new();

pub fn claim() -> bool {
    let dir = user_data_dir();
    let _ = fs::create_dir_all(&dir);
    let port_file = dir.join("instance-port");
    let Ok(lock) = File::options().create(true).append(true).open(dir.join("instance.lock")) else { return true };
    if lock.try_lock().is_err() {
        if startup_flag("multiInstance") {
            let mut own = dir.into_os_string();
            own.push(format!("-instance-{}", std::process::id()));
            unsafe { std::env::set_var("RIFF_USER_DATA_DIR", own) };
            return true;
        }
        let port = fs::read_to_string(port_file).ok().and_then(|p| p.trim().parse::<u16>().ok());
        let _ = port.map(|p| TcpStream::connect((Ipv4Addr::LOCALHOST, p)));
        return false;
    }
    let _ = LOCK.set(lock);
    if let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)) {
        let _ = listener.local_addr().map(|a| fs::write(port_file, a.port().to_string()));
        let _ = std::thread::Builder::new().name("riff-instance".into()).stack_size(128 * 1024).spawn(move || {
            for _ in listener.incoming().flatten() {
                if !startup_flag("multiInstance") {
                    ask(Ask::Show);
                }
            }
        });
    }
    true
}
