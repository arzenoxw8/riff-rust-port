use riff_core::paths::{startup_flag, user_data_dir};
use std::fs::{self, File};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::Mutex;

static LOCK: Mutex<Option<File>> = Mutex::new(None);

pub fn claim() -> bool {
    let dir = user_data_dir();
    let _ = fs::create_dir_all(&dir);
    let port_file = dir.join("instance-port");
    let Ok(lock) = File::create(dir.join("instance.lock")) else { return true };
    if lock.try_lock().is_err() {
        if startup_flag("multiInstance") {
            let mut own = dir.into_os_string();
            own.push(format!("-instance-{}", std::process::id()));
            std::env::set_var("RIFF_USER_DATA_DIR", own);
            return true;
        }
        let port = fs::read_to_string(port_file).ok().and_then(|p| p.trim().parse::<u16>().ok());
        let _ = port.map(|p| TcpStream::connect((Ipv4Addr::LOCALHOST, p)));
        return false;
    }
    *LOCK.lock().unwrap_or_else(|e| e.into_inner()) = Some(lock);
    if let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)) {
        let _ = listener.local_addr().map(|a| fs::write(port_file, a.port().to_string()));
        std::thread::spawn(move || {
            for _ in listener.incoming().flatten() {
                if !startup_flag("multiInstance") {
                    crate::window::reveal();
                }
            }
        });
    }
    true
}

pub fn release() {
    LOCK.lock().unwrap_or_else(|e| e.into_inner()).take();
}
