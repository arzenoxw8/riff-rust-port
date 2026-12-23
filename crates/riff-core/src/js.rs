use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

static NULL: Value = Value::Null;

pub trait Js {
    fn at(&self, path: &str) -> &Value;
    fn text(&self) -> &str;
    fn string(&self) -> String;
    fn string_or_empty(&self) -> String;
    fn number(&self) -> f64;
    fn number_or_zero(&self) -> f64;
    fn truthy(&self) -> bool;
    fn items(&self) -> &[Value];
    fn first(&self, paths: &[&str]) -> &Value;
}

impl Js for Value {
    fn at(&self, path: &str) -> &Value {
        let mut current = self;
        for key in path.split('.') {
            let next = match current {
                Value::Object(map) => map.get(key),
                Value::Array(list) => key.parse::<usize>().ok().and_then(|i| list.get(i)),
                _ => None,
            };
            match next {
                Some(value) => current = value,
                None => return &NULL,
            }
        }
        current
    }

    fn text(&self) -> &str {
        self.as_str().unwrap_or("")
    }

    fn string(&self) -> String {
        match self {
            Value::Null => "null".into(),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => number_to_string(n.as_f64().unwrap_or(0.0)),
            Value::String(s) => s.clone(),
            Value::Array(list) => list
                .iter()
                .map(|v| if v.is_null() { String::new() } else { v.string() })
                .collect::<Vec<_>>()
                .join(","),
            Value::Object(_) => "[object Object]".into(),
        }
    }

    fn string_or_empty(&self) -> String {
        if self.truthy() {
            self.string()
        } else {
            String::new()
        }
    }

    fn number(&self) -> f64 {
        match self {
            Value::Null => 0.0,
            Value::Bool(b) => f64::from(u8::from(*b)),
            Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
            Value::String(s) => to_number(s),
            Value::Array(list) if list.is_empty() => 0.0,
            Value::Array(list) if list.len() == 1 => list[0].number(),
            _ => f64::NAN,
        }
    }

    fn number_or_zero(&self) -> f64 {
        let n = self.number();
        if n.is_nan() {
            0.0
        } else {
            n
        }
    }

    fn truthy(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
            Value::String(s) => !s.is_empty(),
            _ => true,
        }
    }

    fn items(&self) -> &[Value] {
        self.as_array().map_or(&[], Vec::as_slice)
    }

    fn first(&self, paths: &[&str]) -> &Value {
        paths.iter().map(|p| self.at(p)).find(|v| v.truthy()).unwrap_or(&NULL)
    }
}

pub fn to_number(s: &str) -> f64 {
    let t = trim(s);
    if t.is_empty() {
        return 0.0;
    }
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return u64::from_str_radix(hex, 16).map_or(f64::NAN, |v| v as f64);
    }
    match t {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    if t.bytes().any(|b| !matches!(b, b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')) {
        return f64::NAN;
    }
    t.parse().unwrap_or(f64::NAN)
}

pub fn parse_int(s: &str) -> Option<i64> {
    let t = trim(s);
    let (sign, digits) = match t.as_bytes().first() {
        Some(b'-') => (-1, &t[1..]),
        Some(b'+') => (1, &t[1..]),
        _ => (1, t),
    };
    let end = digits.bytes().take_while(u8::is_ascii_digit).count();
    if end == 0 {
        return None;
    }
    digits[..end].parse::<i64>().ok().map(|n| n * sign)
}

pub fn parse_float(s: &str) -> Option<f64> {
    let t = trim(s);
    let bytes = t.as_bytes();
    let mut i = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let digits_from = i;
    let mut dot = false;
    while i < bytes.len() && (bytes[i].is_ascii_digit() || (bytes[i] == b'.' && !dot)) {
        dot |= bytes[i] == b'.';
        i += 1;
    }
    if !bytes[digits_from..i].iter().any(u8::is_ascii_digit) {
        return None;
    }
    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
        let mut j = i + 1;
        if j < bytes.len() && matches!(bytes[j], b'+' | b'-') {
            j += 1;
        }
        let exp_from = j;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j > exp_from {
            i = j;
        }
    }
    t[..i].parse().ok()
}

pub fn number_to_string(n: f64) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    if n == 0.0 {
        return "0".into();
    }
    let abs = n.abs();
    if (1e-6..1e21).contains(&abs) {
        return format!("{n}");
    }
    let s = format!("{n:e}");
    match s.split_once('e') {
        Some((m, e)) if !e.starts_with('-') => format!("{m}e+{e}"),
        _ => s,
    }
}

pub fn num(n: f64) -> Value {
    if !n.is_finite() {
        return Value::Null;
    }
    if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 {
        Value::from(n as i64)
    } else {
        Value::from(n)
    }
}

pub fn math_round(n: f64) -> f64 {
    (n + 0.5).floor()
}

pub fn is_space(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}

pub fn trim(s: &str) -> &str {
    s.trim_matches(is_space)
}

pub fn len(s: &str) -> usize {
    s.encode_utf16().count()
}

pub fn slice(s: &str, start: usize, end: usize) -> String {
    let units: Vec<u16> = s.encode_utf16().skip(start).take(end.saturating_sub(start)).collect();
    String::from_utf16_lossy(&units)
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

pub fn iso_from_ms(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60,
        ms.rem_euclid(1000)
    )
}

const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

pub fn encode_component(s: &str) -> String {
    utf8_percent_encode(s, COMPONENT).to_string()
}

pub fn decode_component(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'%' {
            let ok = bytes.get(i + 1..i + 3).is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit));
            if !ok {
                return None;
            }
        }
    }
    percent_encoding::percent_decode_str(s).decode_utf8().ok().map(|c| c.into_owned())
}

pub fn random_base36(n: usize) -> String {
    use rand::Rng;
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut rng = rand::thread_rng();
    (0..n).map(|_| DIGITS[rng.gen_range(0..36)] as char).collect()
}

pub fn to_base36(mut n: u64) -> String {
    let mut out = Vec::new();
    loop {
        out.push(char::from_digit((n % 36) as u32, 36).unwrap_or('0'));
        n /= 36;
        if n == 0 {
            break;
        }
    }
    out.iter().rev().collect()
}

enum Engine {
    Plain(regex::Regex),
    Look(Box<fancy_regex::Regex>),
}

pub struct JsRe(Engine);

pub struct Caps<'a> {
    text: &'a str,
    spans: Vec<Option<(usize, usize)>>,
}

impl<'a> Caps<'a> {
    pub fn get(&self, i: usize) -> Option<&'a str> {
        let (start, end) = self.span(i)?;
        Some(&self.text[start..end])
    }

    pub fn str(&self, i: usize) -> &'a str {
        self.get(i).unwrap_or("")
    }

    pub fn span(&self, i: usize) -> Option<(usize, usize)> {
        self.spans.get(i).copied().flatten()
    }
}

impl JsRe {
    pub fn new(pattern: &str, flags: &str) -> Result<Self, String> {
        let inline: String = flags.chars().filter(|c| matches!(c, 'i' | 'm' | 's')).collect();
        let prefix = if inline.is_empty() { String::new() } else { format!("(?{inline})") };
        if let Ok(re) = regex::Regex::new(&format!("{prefix}{}", translate(pattern, "(?-u:\\b)", "(?-u:\\B)"))) {
            return Ok(Self(Engine::Plain(re)));
        }
        const W: &str = "[0-9A-Za-z_]";
        let boundary = format!("(?:(?<={W})(?!{W})|(?<!{W})(?={W}))");
        let inner = format!("(?:(?<={W})(?={W})|(?<!{W})(?!{W}))");
        fancy_regex::Regex::new(&format!("{prefix}{}", translate(pattern, &boundary, &inner)))
            .map(|re| Self(Engine::Look(Box::new(re))))
            .map_err(|e| format!("{pattern}: {e}"))
    }

    pub fn test(&self, s: &str) -> bool {
        match &self.0 {
            Engine::Plain(re) => re.is_match(s),
            Engine::Look(re) => re.is_match(s).unwrap_or(false),
        }
    }

    pub fn captures<'a>(&self, s: &'a str) -> Option<Caps<'a>> {
        let spans = match &self.0 {
            Engine::Plain(re) => {
                re.captures(s)?.iter().map(|m| m.map(|m| (m.start(), m.end()))).collect()
            }
            Engine::Look(re) => {
                re.captures(s).ok()??.iter().map(|m| m.map(|m| (m.start(), m.end()))).collect()
            }
        };
        Some(Caps { text: s, spans })
    }

    pub fn group(&self, s: &str, index: usize) -> Option<String> {
        self.captures(s)?.get(index).map(str::to_string)
    }

    pub fn find<'a>(&self, s: &'a str) -> Option<(usize, usize, &'a str)> {
        let span = match &self.0 {
            Engine::Plain(re) => re.find(s).map(|m| (m.start(), m.end())),
            Engine::Look(re) => re.find(s).ok().flatten().map(|m| (m.start(), m.end())),
        };
        span.map(|(start, end)| (start, end, &s[start..end]))
    }

    pub fn all<'a>(&self, s: &'a str) -> Vec<Caps<'a>> {
        match &self.0 {
            Engine::Plain(re) => re
                .captures_iter(s)
                .map(|c| Caps { text: s, spans: c.iter().map(|m| m.map(|m| (m.start(), m.end()))).collect() })
                .collect(),
            Engine::Look(re) => re
                .captures_iter(s)
                .filter_map(Result::ok)
                .map(|c| Caps { text: s, spans: c.iter().map(|m| m.map(|m| (m.start(), m.end()))).collect() })
                .collect(),
        }
    }

    pub fn replace(&self, s: &str, with: &str) -> String {
        match self.find(s) {
            Some((start, end, _)) => format!("{}{}{}", &s[..start], with, &s[end..]),
            None => s.to_string(),
        }
    }

    pub fn replace_all(&self, s: &str, with: &str) -> String {
        self.replace_all_with(s, |_| with.to_string())
    }

    pub fn replace_all_with(&self, s: &str, mut f: impl FnMut(&Caps) -> String) -> String {
        let mut out = String::with_capacity(s.len());
        let mut last = 0;
        for caps in self.all(s) {
            if let Some((start, end)) = caps.span(0) {
                out.push_str(&s[last..start]);
                out.push_str(&f(&caps));
                last = end;
            }
        }
        out.push_str(&s[last..]);
        out
    }

    pub fn split<'a>(&self, s: &'a str) -> Vec<&'a str> {
        if s.is_empty() {
            return if self.test(s) { vec![] } else { vec![s] };
        }
        let mut out = Vec::new();
        let mut last = 0;
        for (start, end) in self.all(s).iter().filter_map(|c| c.span(0)) {
            if start == end {
                continue;
            }
            out.push(&s[last..start]);
            last = end;
        }
        out.push(&s[last..]);
        out
    }
}

fn translate(pattern: &str, boundary: &str, inner: &str) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::with_capacity(pattern.len() + 16);
    let mut in_class = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() {
            let n = chars[i + 1];
            i += 2;
            match n {
                'b' if !in_class => out.push_str(boundary),
                'B' if !in_class => out.push_str(inner),
                'w' => out.push_str(if in_class { "0-9A-Za-z_" } else { "[0-9A-Za-z_]" }),
                'W' => out.push_str("[^0-9A-Za-z_]"),
                'd' => out.push_str(if in_class { "0-9" } else { "[0-9]" }),
                'D' => out.push_str("[^0-9]"),
                's' => out.push_str(if in_class { "\\s\\x{feff}" } else { "[\\s\\x{feff}]" }),
                'S' => out.push_str(if in_class { "\\S" } else { "[^\\s\\x{feff}]" }),
                'u' => {
                    let hex: String = chars[i..(i + 4).min(chars.len())].iter().collect();
                    out.push_str(&format!("\\x{{{hex}}}"));
                    i += 4;
                }
                '/' => out.push('/'),
                '0' => out.push_str("\\x{0}"),
                '\'' | '"' | '`' | '%' | '!' | '@' | ':' | ',' | ';' | '=' | '<' | '>' | '_' | ' ' => {
                    out.push(n);
                }
                _ => {
                    out.push('\\');
                    out.push(n);
                }
            }
            continue;
        }
        if in_class {
            match c {
                ']' => {
                    in_class = false;
                    out.push(c);
                }
                '[' => out.push_str("\\["),
                '&' | '~' => {
                    out.push('\\');
                    out.push(c);
                }
                _ => out.push(c),
            }
        } else if c == '[' {
            in_class = true;
            out.push(c);
            if chars.get(i + 1) == Some(&'^') {
                out.push('^');
                i += 1;
            }
        } else if c == '.' {
            out.push_str("[^\\n\\r\\x{2028}\\x{2029}]");
        } else {
            out.push(c);
        }
        i += 1;
    }
    out
}

#[macro_export]
macro_rules! jre {
    ($pattern:expr) => {
        $crate::jre!($pattern, "")
    };
    ($pattern:expr, $flags:expr) => {{
        static RE: std::sync::OnceLock<$crate::js::JsRe> = std::sync::OnceLock::new();
        RE.get_or_init(|| $crate::js::JsRe::new($pattern, $flags).expect("static pattern"))
    }};
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_follow_js() {
        assert_eq!(number_to_string(1.0), "1");
        assert_eq!(number_to_string(1.5), "1.5");
        assert_eq!(number_to_string(1e21), "1e+21");
        assert_eq!(number_to_string(1e-7), "1e-7");
        assert_eq!(parse_int("12abc"), Some(12));
        assert_eq!(parse_int("x"), None);
        assert_eq!(parse_float("3.5s"), Some(3.5));
        assert!(to_number("1a").is_nan());
        assert_eq!(math_round(-2.5), -2.0);
        assert_eq!(iso_from_ms(1_709_164_800_123), "2024-02-29T00:00:00.123Z");
    }

    #[test]
    fn paths_and_truthiness() {
        let v = json!({"a": [{"b": "x"}], "n": 0, "s": ""});
        assert_eq!(v.at("a.0.b").text(), "x");
        assert!(v.at("a.1.b").is_null());
        assert!(!v.at("n").truthy() && !v.at("s").truthy() && v.at("a").truthy());
    }

    #[test]
    fn regexes_use_js_classes() {
        assert!(!jre!(r"\bбля\b").test("бля"));
        assert!(!jre!(r"^\w+$").test("é"));
        assert!(jre!(r"[\w&-]+").test("a&b"));
        assert!(jre!(r"^[^[]+$").test("abc"));
        assert_eq!(jre!(r"\s*,\s*").split("a , b,c"), vec!["a", "b", "c"]);
        assert_eq!(jre!(r"\u0451", "gi").replace_all("ёЁ", "е"), "ее");
        assert_eq!(jre!(r"(?:^|[^a])b(?=c)").replace("xbc", "-"), "-c");
    }
}
