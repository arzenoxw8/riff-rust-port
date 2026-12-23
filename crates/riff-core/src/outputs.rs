#[cfg(target_os = "linux")]
mod linux {
    use crate::cache::lock;
    use crate::js::Js;
    use crate::process;
    use crate::Emit;
    use serde_json::{json, Value};
    use std::collections::HashSet;
    use std::process::Stdio;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, BufReader};

    static WATCHING: AtomicBool = AtomicBool::new(false);
    static KNOWN: Mutex<Option<HashSet<String>>> = Mutex::new(None);

    async fn query(kind: &str) -> Option<Value> {
        let done = process::run("pactl", ["-f", "json", "list", kind], Duration::from_secs(4)).await.ok()?;
        done.ok().then(|| serde_json::from_slice(&done.stdout).ok()).flatten()
    }

    pub async fn list() -> Option<Value> {
        let sinks = query("sinks").await?;
        let describe = |s: &Value| {
            json!({ "deviceId": s.at("name"), "label": s.first(&["description", "name"]), "kind": "audiooutput", "groupId": "" })
        };
        Some(sinks.items().iter().map(describe).collect())
    }

    fn family() -> HashSet<u32> {
        let mut parents = Vec::new();
        for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
            let stat = std::fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
            let parent = stat.rsplit(')').next().and_then(|r| r.split_whitespace().nth(1)).and_then(|p| p.parse::<u32>().ok());
            parents.extend(parent.map(|p| (pid, p)));
        }
        let mut family = HashSet::from([std::process::id()]);
        loop {
            let before = family.len();
            for (pid, parent) in &parents {
                if family.contains(parent) {
                    family.insert(*pid);
                }
            }
            if family.len() == before {
                return family;
            }
        }
    }

    fn process_of(entry: &Value) -> Option<u32> {
        let about = entry.at("properties");
        ["application.process.id", "pipewire.sec.pid"].iter().find_map(|key| about.get(*key)?.as_str()?.parse().ok())
    }

    pub async fn select(sink: &str) -> Result<(), String> {
        let sink = if sink.is_empty() || sink == "default" { "@DEFAULT_SINK@" } else { sink };
        let streams = query("sink-inputs").await.ok_or("Audio devices are unavailable")?;
        let clients = query("clients").await.unwrap_or_default();
        let family = family();
        for stream in streams.items() {
            let client = stream.at("client").string();
            let owner = clients.items().iter().find(|c| c.at("index").string() == client);
            let pid = process_of(stream).or_else(|| owner.and_then(process_of));
            if !pid.is_some_and(|p| family.contains(&p)) {
                continue;
            }
            let index = stream.at("index").string();
            let moved = process::run("pactl", ["move-sink-input", &index, sink], Duration::from_secs(4)).await?;
            if !moved.ok() {
                return Err(moved.stderr.trim().to_string());
            }
        }
        Ok(())
    }

    async fn changed() -> bool {
        let Some(sinks) = query("sinks").await else { return false };
        let names: HashSet<String> = sinks.items().iter().map(|s| s.at("name").string()).collect();
        let mut known = lock(&KNOWN);
        let differs = known.as_ref().is_some_and(|k| *k != names);
        *known = Some(names);
        differs
    }

    pub fn watch(emit: Emit) {
        if WATCHING.swap(true, Ordering::Relaxed) {
            return;
        }
        tokio::spawn(async move {
            changed().await;
            let mut command = process::command("pactl");
            command.arg("subscribe").env("LC_ALL", "C").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
            if let Ok(mut child) = command.spawn() {
                if let Some(out) = child.stdout.take() {
                    let mut lines = BufReader::new(out).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        if line.contains(" on sink #") && !line.contains("'change'") && changed().await {
                            emit("audio-devices-changed", Value::Null);
                        }
                    }
                }
            }
            WATCHING.store(false, Ordering::Relaxed);
        });
    }
}

#[cfg(target_os = "linux")]
pub use linux::{list, select, watch};

#[cfg(not(target_os = "linux"))]
pub async fn list() -> Option<serde_json::Value> {
    None
}

#[cfg(not(target_os = "linux"))]
pub async fn select(_sink: &str) -> Result<(), String> {
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn watch(_emit: crate::Emit) {}
