use serde_json::{json, Value};

#[derive(Default)]
struct Usage {
    app: u64,
    page: u64,
    network: u64,
    other: u64,
}

pub fn usage() -> Value {
    let mut used = Usage::default();
    for (index, (name, bytes)) in platform::processes().into_iter().enumerate() {
        let slot = if index == 0 {
            &mut used.app
        } else if name.contains("WebKitNetwork") {
            &mut used.network
        } else if name.contains("WebKit") || name.contains("msedgewebview2") {
            &mut used.page
        } else {
            &mut used.other
        };
        *slot += bytes;
    }
    let (total, available) = platform::system();
    json!({
        "app": used.app,
        "page": used.page,
        "network": used.network,
        "other": used.other,
        "total": used.app + used.page + used.network + used.other,
        "systemTotal": total,
        "systemUsed": total.saturating_sub(available),
    })
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod platform {
    use std::fs;

    fn field(text: &str, name: &str) -> Option<u64> {
        let line = text.lines().find_map(|l| l.strip_prefix(name))?;
        line.split_whitespace().next()?.parse::<u64>().ok().map(|kb| kb * 1024)
    }

    fn size(pid: u32) -> u64 {
        let read = |file: &str| fs::read_to_string(format!("/proc/{pid}/{file}")).unwrap_or_default();
        field(&read("smaps_rollup"), "Pss:").or_else(|| field(&read("status"), "VmRSS:")).unwrap_or(0)
    }

    fn children(pid: u32) -> Vec<u32> {
        let Ok(tasks) = fs::read_dir(format!("/proc/{pid}/task")) else { return Vec::new() };
        tasks
            .flatten()
            .filter_map(|t| fs::read_to_string(t.path().join("children")).ok())
            .flat_map(|list| list.split_whitespace().filter_map(|p| p.parse().ok()).collect::<Vec<_>>())
            .collect()
    }

    pub fn processes() -> Vec<(String, u64)> {
        let mut waiting = vec![std::process::id()];
        let mut found = Vec::new();
        while let Some(pid) = waiting.pop() {
            found.push((fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default(), size(pid)));
            waiting.extend(children(pid));
        }
        found
    }

    pub fn system() -> (u64, u64) {
        let text = fs::read_to_string("/proc/meminfo").unwrap_or_default();
        (field(&text, "MemTotal:").unwrap_or(0), field(&text, "MemAvailable:").unwrap_or(0))
    }
}

#[cfg(windows)]
mod platform {
    use std::mem::{size_of, zeroed};
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
    };
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    fn snapshot() -> Vec<(u32, u32, String)> {
        let mut found = Vec::new();
        unsafe {
            let list = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if list == INVALID_HANDLE_VALUE {
                return found;
            }
            let mut entry: PROCESSENTRY32W = zeroed();
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(list, &mut entry);
            while more != 0 {
                let end = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
                found.push((entry.th32ProcessID, entry.th32ParentProcessID, String::from_utf16_lossy(&entry.szExeFile[..end])));
                more = Process32NextW(list, &mut entry);
            }
            CloseHandle(list);
        }
        found
    }

    fn size(pid: u32) -> u64 {
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return 0;
            }
            let mut full: PROCESS_MEMORY_COUNTERS_EX2 = zeroed();
            let mut basic: PROCESS_MEMORY_COUNTERS = zeroed();
            let full_size = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
            K32GetProcessMemoryInfo(process, (&raw mut full).cast(), full_size);
            K32GetProcessMemoryInfo(process, &mut basic, size_of::<PROCESS_MEMORY_COUNTERS>() as u32);
            let bytes = if full.PrivateWorkingSetSize > 0 { full.PrivateWorkingSetSize } else { basic.PagefileUsage } as u64;
            CloseHandle(process);
            bytes
        }
    }

    pub fn processes() -> Vec<(String, u64)> {
        let all = snapshot();
        let mut tree = vec![std::process::id()];
        let mut next = 0;
        while next < tree.len() {
            let parent = tree[next];
            let children: Vec<u32> = all.iter().filter(|p| p.1 == parent && !tree.contains(&p.0)).map(|p| p.0).collect();
            tree.extend(children);
            next += 1;
        }
        let name = |pid| all.iter().find(|p| p.0 == pid).map(|p| p.2.clone()).unwrap_or_default();
        tree.into_iter().map(|pid| (name(pid), size(pid))).collect()
    }

    pub fn system() -> (u64, u64) {
        unsafe {
            let mut status: MEMORYSTATUSEX = zeroed();
            status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
            if GlobalMemoryStatusEx(&mut status) == 0 { (0, 0) } else { (status.ullTotalPhys, status.ullAvailPhys) }
        }
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
mod platform {
    pub fn processes() -> Vec<(String, u64)> {
        Vec::new()
    }

    pub fn system() -> (u64, u64) {
        (0, 0)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn measures_this_process_and_its_children() {
        let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        let now = usage();
        child.kill().unwrap();
        child.wait().unwrap();
        let n = |key: &str| now[key].as_u64().unwrap();
        assert!(n("app") > 0 && n("other") > 0);
        assert_eq!(n("total"), n("app") + n("page") + n("network") + n("other"));
        assert!(n("systemUsed") < n("systemTotal"));
    }
}
