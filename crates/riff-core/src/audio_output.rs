use serde_json::{json, Value};

#[cfg(target_os = "linux")]
pub async fn info() -> Value {
    use crate::{jre, js::trim, process};
    use std::time::Duration;

    async fn out(program: &str, args: &[&str]) -> Option<String> {
        let res = process::run(program, args, Duration::from_millis(1500)).await.ok()?;
        (res.ok() && !res.stdout.is_empty()).then(|| res.text())
    }

    let mut name = String::new();
    let mut bt_address = String::new();
    if let Some(text) = out("wpctl", &["inspect", "@DEFAULT_AUDIO_SINK@"]).await {
        let field = |re: &crate::js::JsRe| re.group(&text, 1).map_or_else(String::new, |s| trim(&s).to_string());
        name = field(jre!(r#"node\.description\s*=\s*"([^"]+)""#));
        bt_address = field(jre!(r#"api\.bluez5\.address\s*=\s*"([^"]+)""#));
    }
    if name.is_empty() {
        if let (Some(info), Some(sinks)) = (out("pactl", &["info"]).await, out("pactl", &["list", "sinks"]).await) {
            if let Some(sink) = jre!(r"Default Sink:\s*([^\r\n]+)").group(&info, 1) {
                name = jre!(r"Sink #\d+")
                    .split(&sinks)
                    .into_iter()
                    .find(|b| b.contains(trim(&sink)))
                    .and_then(|b| jre!(r"Description:\s*([^\r\n]+)").group(b, 1))
                    .map_or_else(String::new, |s| trim(&s).to_string());
            }
        }
    }
    let mut battery = None;
    if let Some(text) = out("upower", &["-d"]).await {
        battery = jre!(r"Device:\s*")
            .split(&text)
            .into_iter()
            .filter(|dev| {
                dev.contains("headset")
                    || (!bt_address.is_empty() && dev.contains(&bt_address.replace(':', "_")))
                    || (!name.is_empty() && dev.contains(&name))
            })
            .find_map(|dev| jre!(r"percentage:\s*(\d+)%").group(dev, 1)?.parse::<i64>().ok());
    }
    if battery.is_none() {
        let args: Vec<&str> =
            if bt_address.is_empty() { vec!["info"] } else { vec!["info", bt_address.as_str()] };
        if let Some(text) = out("bluetoothctl", &args).await {
            battery = jre!(r"Battery Percentage:\s*(?:0x[0-9a-fA-F]+\s*)?\(?(\d+)\)?")
                .group(&text, 1)
                .and_then(|s| s.parse().ok());
            if name.is_empty() {
                name = jre!(r"Alias:\s*([^\r\n]+)")
                    .group(&text, 1)
                    .or_else(|| jre!(r"Name:\s*([^\r\n]+)").group(&text, 1))
                    .map_or_else(String::new, |s| trim(&s).to_string());
            }
        }
    }
    let label = if name.is_empty() { "Default output" } else { name.as_str() };
    json!({ "name": label, "battery": battery })
}

#[cfg(not(target_os = "linux"))]
pub async fn info() -> Value {
    json!({ "name": "Default output", "battery": null })
}
