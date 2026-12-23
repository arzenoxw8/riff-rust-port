use crate::jre;
use crate::js;
use crate::net::Request;
use super::youtube::UA_WEB;

#[derive(Default)]
pub struct Page {
    pub status: u16,
    pub body: String,
}

pub async fn fetch(url: &str, timeout_ms: u64) -> Result<Page, String> {
    let request = Request::get(url).ua(UA_WEB).header("Accept-Language", "en-US,en;q=0.9").timeout(timeout_ms);
    let res = request.send().await?;
    Ok(Page { status: res.status(), body: res.text().await? })
}

pub fn decode(text: &str) -> String {
    let mut out = text.to_string();
    for (from, to) in [("&quot;", "\""), ("&amp;", "&"), ("&#39;", "'"), ("&lt;", "<"), ("&gt;", ">"), ("&nbsp;", " ")] {
        out = out.replace(from, to);
    }
    let char_of = |code: Option<u32>| code.and_then(char::from_u32).map(String::from).unwrap_or_default();
    out = jre!(r"&#(\d+);").replace_all_with(&out, |c| char_of(c.str(1).parse().ok()));
    jre!(r"&#x([0-9a-fA-F]+);").replace_all_with(&out, |c| char_of(u32::from_str_radix(c.str(1), 16).ok()))
}

pub fn strip_tags(text: &str) -> String {
    let text = decode(&jre!(r"<[^>]+>").replace_all(text, " "));
    js::trim(&jre!(r"\s+").replace_all(&text, " ")).to_string()
}
