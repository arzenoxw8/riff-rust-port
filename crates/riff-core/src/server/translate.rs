use super::reply::Reply;
use crate::jre;
use crate::js::{self, encode_component, Js};
use crate::net::Request;
use crate::paths::{read_json, DATA_DIR};
use futures_util::future::join_all;
use serde_json::{json, Map, Value};
use std::path::PathBuf;

const FIXES_RU: [(&str, &str); 10] = [
    ("About", "О приложении"),
    ("About the artist", "Об исполнителе"),
    ("Follow", "Подписаться"),
    ("Following", "Вы подписаны"),
    ("Word", "Слово"),
    ("Line", "Строка"),
    ("Default output", "Устройство по умолчанию"),
    ("No local tracks in library yet.", "В библиотеке пока нет локальных треков."),
    ("Add files", "Добавить файлы"),
    ("Volume", "Громкость"),
];

fn deepl_code(lang: &str) -> Option<String> {
    let known = [
        "en", "ru", "uk", "de", "fr", "es", "it", "pt", "pl", "nl", "ja", "ko", "tr", "sv", "da", "fi", "cs", "ro", "hu",
        "el", "bg", "id",
    ];
    match lang {
        "zh-CN" | "zh-TW" => Some("ZH".into()),
        l if known.contains(&l) => Some(l.to_uppercase()),
        _ => None,
    }
}

async fn deepl(text: &str, target: &str, key: &str) -> Option<Vec<String>> {
    let host = if key.ends_with(":fx") { "api-free.deepl.com" } else { "api.deepl.com" };
    let lines: Vec<&str> = text.split('\n').collect();
    let body = json!({ "text": lines, "target_lang": target, "preserve_formatting": true });
    let request = Request::post_json(format!("https://{host}/v2/translate"), &body)
        .header("Authorization", &format!("DeepL-Auth-Key {key}"))
        .timeout(9000);
    let data = request.json().await?;
    let list = data.at("translations").as_array()?;
    Some(list.iter().map(|t| t.at("text").string_or_empty()).collect())
}

async fn google(text: &str, to: &str) -> Option<Vec<String>> {
    let to = js::trim(to);
    let to = if jre!("^(zh-(?:CN|TW)|mni-Mtei)$", "i").test(to) { to } else { to.split(['-', '_']).next()? };
    if text.is_empty() || to.is_empty() {
        return None;
    }
    let url = format!(
        "https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl={}&dt=t",
        encode_component(to)
    );
    let data = Request::post_form(url, format!("q={}", encode_component(text)))
        .ua("Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/131.0.0.0 Safari/537.36")
        .timeout(6000)
        .json()
        .await?;
    let joined: String = data.at("0").as_array()?.iter().map(|s| s.at("0").string_or_empty()).collect();
    Some(joined.split('\n').map(|s| js::trim(s).to_string()).collect())
}

async fn lines_of(text: &str, to: &str, key: &str) -> Option<Vec<String>> {
    if text.is_empty() {
        return None;
    }
    let safe = jre!(r"\bRiff\b").replace_all(text, "__RIFF_BRAND__");
    let mut found = None;
    if let Some(code) = deepl_code(to).filter(|_| !key.is_empty()) {
        found = deepl(&safe, &code, key).await;
    }
    if found.is_none() {
        found = google(&safe, to).await;
    }
    let clean = |s: String| {
        let s = s.replace("__RIFF_BRAND__", "Riff").replace("__RIFF_APP__", "Riff");
        let s = js::trim(&s);
        if s.contains("linux.do") || jre!(r"https?:\/\/", "i").test(s) { String::new() } else { s.to_string() }
    };
    Some(found?.into_iter().map(clean).collect())
}

pub async fn translate(payload: &Value) -> Reply {
    let lines: Vec<String> = payload.first(&["texts", "lines"]).items().iter().map(Js::string_or_empty).collect();
    let to = super::youtube::or_str(payload.first(&["targetLang", "to"]), "en");
    let key = payload.first(&["apiKey", "deeplKey"]).string_or_empty();
    let key = js::trim(&key);
    let mut chunks: Vec<Vec<&str>> = Vec::new();
    let mut size = 0;
    for line in &lines {
        let length = js::len(line) + 1;
        match chunks.last_mut() {
            Some(chunk) if size + length <= 1800 => {
                chunk.push(line);
                size += length;
            }
            _ => {
                chunks.push(vec![line]);
                size = length;
            }
        }
    }
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    for chunk in chunks {
        let whole = lines_of(&chunk.join("\n"), &to, key).await.filter(|l| l.len() == chunk.len());
        if let Some(found) = whole {
            out.extend(found);
            continue;
        }
        for line in chunk {
            if js::trim(line).is_empty() {
                out.push(String::new());
                continue;
            }
            let single = lines_of(line, &to, key).await.and_then(|l| l.into_iter().next()).filter(|s| !s.is_empty());
            out.push(single.unwrap_or_else(|| line.to_string()));
        }
    }
    Reply::ok(json!({ "success": true, "translations": out }))
}

fn dir() -> PathBuf {
    DATA_DIR.join("i18n")
}

pub fn prepare() {
    let _ = std::fs::create_dir_all(dir());
    for file in std::fs::read_dir(dir()).into_iter().flatten().flatten().map(|e| e.path()) {
        let json = file.extension().is_some_and(|e| e == "json");
        if json && std::fs::read_to_string(&file).is_ok_and(|t| t.contains("linux.do")) {
            let _ = std::fs::remove_file(file);
        }
    }
}

fn usable(value: &str) -> bool {
    let v = js::trim(value);
    !v.is_empty() && !v.contains('\u{FFFD}') && !jre!(r"https?:\/\/|linux\.do", "i").test(v)
}

fn one_line(s: &str) -> String {
    jre!(r"\r?\n+").replace_all(s, " ")
}

async fn batch_of(batch: Vec<String>, lang: &str, key: &str) -> Vec<(String, String)> {
    let joined = batch.iter().map(|s| one_line(s)).collect::<Vec<_>>().join("\n");
    let Some(mut found) = lines_of(&joined, lang, key).await else { return vec![] };
    if found.len() != batch.len() {
        found = Vec::new();
        for s in &batch {
            let single = lines_of(&one_line(s), lang, key).await.and_then(|l| l.into_iter().next());
            found.push(single.unwrap_or_default());
        }
    }
    let pairs = batch.into_iter().zip(found);
    pairs.filter(|(from, to)| from != to && usable(to)).collect()
}

pub async fn batch(payload: &Value) -> Reply {
    let key = payload.first(&["apiKey", "deeplKey"]).string_or_empty();
    let key = js::trim(&key);
    let target = super::youtube::or_str(payload.first(&["target", "targetLang", "to"]), "en");
    let lang = jre!("[^a-zA-Z0-9_-]").replace_all(&target, "");
    let texts = payload.at("texts").items();
    let file = dir().join(format!("{lang}.json"));
    let mut dict: Map<String, Value> = match read_json(&file) {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    let before = dict.clone();
    if lang != "en" {
        dict.retain(|k, v| v.as_str().is_some_and(|v| v != k && usable(v)));
    }
    let fixes: &[(&str, &str)] = if lang == "ru" { &FIXES_RU } else { &[] };
    for (from, to) in fixes {
        dict.insert((*from).into(), json!(to));
    }
    let mut missing: Vec<String> = Vec::new();
    for s in texts.iter().filter_map(Value::as_str) {
        if !js::trim(s).is_empty() && !dict.contains_key(s) && !missing.iter().any(|m| m == s) {
            missing.push(s.to_string());
        }
    }
    if lang == "en" {
        dict.extend(missing.iter().map(|s| (s.clone(), json!(s))));
    } else {
        let batches: Vec<Vec<String>> = missing.chunks(25).map(<[String]>::to_vec).collect();
        for group in batches.chunks(3) {
            for pairs in join_all(group.iter().cloned().map(|b| batch_of(b, &lang, key))).await {
                dict.extend(pairs.into_iter().map(|(k, v)| (k, json!(v))));
            }
        }
    }
    if dict != before {
        if let Ok(text) = serde_json::to_string_pretty(&dict) {
            let _ = tokio::fs::write(file, text).await;
        }
    }
    let of = |s: &Value| dict.get(s.text()).map(Js::text).filter(|v| usable(v)).unwrap_or("").to_string();
    let out: Vec<String> = texts.iter().map(of).collect();
    if lang != "en" && !missing.is_empty() && out.iter().all(String::is_empty) {
        return Reply::ok(json!({ "success": false, "error": "Translation failed", "translations": [] }));
    }
    Reply::ok(json!({ "success": true, "translations": out }))
}
