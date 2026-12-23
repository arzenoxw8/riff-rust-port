use crate::{jre, js};
use unicode_normalization::UnicodeNormalization;

pub fn normalize_search(value: &str) -> String {
    let s: String = value
        .nfkd()
        .filter_map(|c| match c {
            '\u{300}'..='\u{36f}'
            | '\u{591}'..='\u{5c7}'
            | '\u{610}'..='\u{61a}'
            | '\u{64b}'..='\u{65f}'
            | '\u{670}'
            | '\u{6d6}'..='\u{6ed}'
            | '\u{640}' => None,
            '\u{6cc}' | '\u{649}' => Some('\u{64a}'),
            '\u{6a9}' => Some('\u{643}'),
            '\u{629}' | '\u{6c1}' => Some('\u{647}'),
            _ => Some(c),
        })
        .collect();
    js::trim(&jre!(r"\s+").replace_all(&s.to_lowercase(), " ")).to_string()
}

pub fn tokenize_search(value: &str) -> Vec<String> {
    let normalized: String = normalize_search(value)
        .nfc()
        .map(|c| if matches!(c, '\u{2018}' | '\u{2019}' | '\u{2bc}' | '`' | '\u{b4}') { '\'' } else { c })
        .collect();
    jre!(r#"[\s\u3010\u3011\u300e\u300f\u300c\u300d()\[\]\-_.,:;!?\/\\|"\u201c\u201d\u00ab\u00bb\u2013\u2014\u30fb\u3001\u3002]+"#)
        .split(&normalized)
        .into_iter()
        .map(|t| t.trim_matches('\''))
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}
