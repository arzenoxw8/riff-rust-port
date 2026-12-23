use crate::paths::user_data_dir;
use crate::{logger, storage};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

const DONE: &str = "riff_web_import";
const DATABASE: &str = "riff_storage_db";
const KEPT: [&str; 2] = ["riff_discord_rpc", "devsize_discord_rpc"];
const SKIPPED: [&str; 4] = ["__riff", "riff_i18n_", "riff_trending_", "riff_audio_analysis_"];

#[derive(Debug, PartialEq)]
pub enum Import {
    Nothing,
    Done(usize),
    Failed(String),
}

type Found = HashMap<String, String>;

pub fn import() -> Import {
    let mut all = match storage::all() {
        Value::Object(all) => all,
        _ => Map::new(),
    };
    if all.contains_key(DONE) {
        return Import::Nothing;
    }
    let result = match read(&user_data_dir()) {
        Ok(found) if found.is_empty() => Import::Nothing,
        Ok(found) => {
            let count = found.len();
            merge(&mut all, found);
            logger::log("info", &format!("Brought over {count} saved values from the older Riff"));
            Import::Done(count)
        }
        Err(problem) => {
            logger::log("error", &format!("The older Riff's data could not be read: {problem}"));
            Import::Failed(problem)
        }
    };
    all.insert(DONE.into(), "1".into());
    storage::save_now(Value::Object(all));
    result
}

fn merge(all: &mut Map<String, Value>, found: Found) {
    for (key, value) in found {
        let cache = key.contains("_cache") || SKIPPED.iter().any(|start| key.starts_with(start));
        if !cache && !(KEPT.contains(&key.as_str()) && all.contains_key(&key)) {
            all.insert(key, value.into());
        }
    }
}

fn read(dir: &Path) -> Result<Found, String> {
    let web = dir.join("webview");
    #[cfg(target_os = "linux")]
    if let Some(found) = webkit::read(&web.join("databases/indexeddb"))? {
        return Ok(found);
    }
    for place in [web.join("EBWebView/Default/IndexedDB"), dir.join("IndexedDB")] {
        let mut stores: Vec<PathBuf> = children(&place).into_iter().filter(|p| p.to_string_lossy().ends_with(".indexeddb.leveldb")).collect();
        stores.sort_by_key(|p| std::cmp::Reverse(fs::metadata(p).and_then(|m| m.modified()).ok()));
        for store in stores {
            let found = chromium::read(&store)?;
            if !found.is_empty() {
                return Ok(found);
            }
        }
    }
    Ok(Found::new())
}

fn children(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect()
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let units: Vec<u16> = bytes.chunks_exact(2).map(|b| unit([b[0], b[1]])).collect();
    String::from_utf16_lossy(&units)
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|b| *b as char).collect()
}

#[cfg(target_os = "linux")]
mod webkit {
    use super::{children, latin1, utf16, Found, DATABASE};
    use rusqlite::Connection;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::SystemTime;

    const TEXT_KEY: [u8; 2] = [0x00, 0x60];
    const TEXT: u8 = 0x10;
    const NARROW: u32 = 1 << 31;

    pub fn read(root: &Path) -> Result<Option<Found>, String> {
        let mut files: Vec<(SystemTime, PathBuf)> = Vec::new();
        let mut dirs = vec![root.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for path in children(&dir) {
                if path.is_dir() {
                    dirs.push(path);
                } else if path.file_name().is_some_and(|n| n == "IndexedDB.sqlite3") {
                    let changed = |p: &Path| fs::metadata(p).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
                    files.push((changed(&path).max(changed(&beside(&path, "-wal"))), path));
                }
            }
        }
        files.sort();
        while let Some((_, file)) = files.pop() {
            if let Some(found) = open(&file)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    fn beside(file: &Path, end: &str) -> PathBuf {
        let mut name = file.as_os_str().to_owned();
        name.push(end);
        name.into()
    }

    fn open(file: &Path) -> Result<Option<Found>, String> {
        let dir = std::env::temp_dir().join(format!("riff-import-{}-{:x}", std::process::id(), rand::random::<u64>()));
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let result = copy(file, &dir).and_then(|copy| rows(&copy).map_err(|e| e.to_string()));
        let _ = fs::remove_dir_all(&dir);
        result
    }

    fn copy(file: &Path, dir: &Path) -> Result<PathBuf, String> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
        }
        let target = dir.join("data");
        fs::copy(file, &target).map_err(|e| e.to_string())?;
        let log = beside(file, "-wal");
        if log.exists() {
            fs::copy(&log, beside(&target, "-wal")).map_err(|e| e.to_string())?;
        }
        Ok(target)
    }

    fn rows(file: &Path) -> rusqlite::Result<Option<Found>> {
        let db = Connection::open(file)?;
        let name: Vec<u8> = db.query_row("SELECT CAST(value AS BLOB) FROM IDBDatabaseInfo WHERE key = 'DatabaseName'", [], |r| r.get(0))?;
        if utf16(&name, u16::from_le_bytes) != DATABASE {
            return Ok(None);
        }
        let mut query = db.prepare(
            "SELECT CAST(r.key AS BLOB), CAST(r.value AS BLOB) FROM Records r JOIN ObjectStoreInfo s ON s.id = r.objectStoreID WHERE CAST(s.name AS TEXT) = 'kv'",
        )?;
        let rows = query.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
        let mut found = Found::new();
        for row in rows {
            let (key, value) = row?;
            if let (Some(key), Some(value)) = (key_text(&key), value_text(&value)) {
                found.insert(key, value);
            }
        }
        Ok(Some(found))
    }

    fn number(bytes: &[u8]) -> Option<u32> {
        Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
    }

    pub fn key_text(bytes: &[u8]) -> Option<String> {
        let rest = bytes.strip_prefix(&TEXT_KEY)?;
        Some(utf16(rest.get(4..4 + number(rest)? as usize * 2)?, u16::from_le_bytes))
    }

    pub fn value_text(bytes: &[u8]) -> Option<String> {
        let rest = bytes.get(4..)?.strip_prefix(&[TEXT])?;
        let size = number(rest)?;
        let length = (size & !NARROW) as usize;
        if size & NARROW != 0 { Some(latin1(rest.get(4..4 + length)?)) } else { Some(utf16(rest.get(4..4 + length * 2)?, u16::from_le_bytes)) }
    }
}

mod chromium {
    use super::{children, latin1, utf16, Found, DATABASE};
    use std::collections::HashMap;
    use std::fs;
    use std::path::Path;

    const BLOCK: usize = 32 * 1024;
    const MAGIC: [u8; 8] = [0x57, 0xfb, 0x80, 0x8b, 0x24, 0x75, 0x47, 0xdb];
    const VALUES: u64 = 1;
    const FILES: u64 = 3;

    type Entries = HashMap<Vec<u8>, (u64, Option<Vec<u8>>)>;

    struct Bytes<'a>(&'a [u8]);

    impl<'a> Bytes<'a> {
        fn take(&mut self, count: usize) -> Option<&'a [u8]> {
            let (head, tail) = self.0.split_at_checked(count)?;
            self.0 = tail;
            Some(head)
        }

        fn byte(&mut self) -> Option<u8> {
            Some(self.take(1)?[0])
        }

        fn varint(&mut self) -> Option<u64> {
            let mut value = 0;
            for shift in (0..64).step_by(7) {
                let byte = self.byte()?;
                value |= u64::from(byte & 0x7f) << shift;
                if byte & 0x80 == 0 {
                    return Some(value);
                }
            }
            None
        }

        fn number(&mut self, size: usize) -> Option<u64> {
            Some(self.take(size)?.iter().rev().fold(0, |all, b| all << 8 | u64::from(*b)))
        }

        fn piece(&mut self) -> Option<&'a [u8]> {
            let size = self.varint()? as usize;
            self.take(size)
        }

        fn text(&mut self) -> Option<String> {
            let size = (self.varint()? as usize).checked_mul(2)?;
            Some(utf16(self.take(size)?, u16::from_be_bytes))
        }
    }

    fn note(all: &mut Entries, key: &[u8], order: u64, value: Option<&[u8]>) {
        if all.get(key).is_none_or(|(old, _)| *old <= order) {
            all.insert(key.to_vec(), (order, value.map(<[u8]>::to_vec)));
        }
    }

    fn batch(all: &mut Entries, record: &[u8]) -> Option<()> {
        let mut rest = Bytes(record);
        let first = rest.number(8)?;
        for step in 0..rest.number(4)? {
            let put = rest.byte()? == 1;
            let key = rest.piece()?;
            let value = if put { Some(rest.piece()?) } else { None };
            note(all, key, first + step, value);
        }
        Some(())
    }

    fn log(all: &mut Entries, file: &[u8]) {
        let mut record = Vec::new();
        for block in file.chunks(BLOCK) {
            let mut rest = Bytes(block);
            while rest.0.len() >= 7 {
                let Some((size, kind)) = rest.take(4).and_then(|_| Some((rest.number(2)? as usize, rest.byte()?))) else { break };
                let Some(part) = rest.take(size).filter(|_| (1..=4).contains(&kind)) else { break };
                if kind <= 2 {
                    record.clear();
                }
                record.extend_from_slice(part);
                if kind == 1 || kind == 4 {
                    batch(all, &record);
                    record.clear();
                }
            }
        }
    }

    fn block(file: &[u8], handle: &mut Bytes) -> Option<Vec<u8>> {
        let (from, size) = (handle.varint()? as usize, handle.varint()? as usize);
        let data = file.get(from..from.checked_add(size)?)?;
        match file.get(from + size)? {
            0 => Some(data.to_vec()),
            1 => snap::raw::Decoder::new().decompress_vec(data).ok(),
            _ => None,
        }
    }

    fn pairs(block: &[u8]) -> Option<Vec<(Vec<u8>, Vec<u8>)>> {
        let split = block.len().checked_sub(4)?;
        let restarts = Bytes(&block[split..]).number(4)? as usize;
        let mut rest = Bytes(block.get(..split.checked_sub(restarts.checked_mul(4)?)?)?);
        let (mut key, mut all) = (Vec::new(), Vec::new());
        while !rest.0.is_empty() {
            let (shared, own, size) = (rest.varint()? as usize, rest.varint()? as usize, rest.varint()? as usize);
            key.truncate(shared);
            key.extend_from_slice(rest.take(own)?);
            all.push((key.clone(), rest.take(size)?.to_vec()));
        }
        Some(all)
    }

    fn table(all: &mut Entries, file: &[u8]) -> Option<()> {
        let end = file.get(file.len().checked_sub(48)?..)?;
        if end[40..] != MAGIC {
            return None;
        }
        let mut handles = Bytes(end);
        (handles.varint()?, handles.varint()?);
        for (_, handle) in pairs(&block(file, &mut handles)?)? {
            for (key, value) in pairs(&block(file, &mut Bytes(&handle))?)? {
                let (key, order) = key.split_at_checked(key.len().checked_sub(8)?)?;
                let order = Bytes(order).number(8)?;
                note(all, key, order >> 8, (order & 0xff == 1).then_some(&value[..]));
            }
        }
        Some(())
    }

    fn place<'a>(key: &'a [u8]) -> Option<(u64, u64, u64, Bytes<'a>)> {
        let mut rest = Bytes(key);
        let sizes = rest.byte()?;
        let size = |shift: u8, mask: u8| usize::from(sizes >> shift & mask) + 1;
        Some((rest.number(size(5, 7))?, rest.number(size(2, 7))?, rest.number(size(0, 3))?, rest))
    }

    fn value(bytes: &[u8]) -> Option<String> {
        let mut rest = Bytes(bytes);
        if rest.byte()? != 0xff {
            return None;
        }
        rest.varint()?;
        loop {
            match rest.byte()? {
                0xfe => drop(rest.take(12)?),
                0xff => drop(rest.varint()?),
                0x00 => {}
                b'"' => return rest.piece().map(latin1),
                b'c' => return rest.piece().map(|p| utf16(p, u16::from_le_bytes)),
                b'S' => return rest.piece().map(|p| String::from_utf8_lossy(p).into_owned()),
                _ => return None,
            }
        }
    }

    fn outside(blobs: &Path, database: u64, list: &[u8]) -> Option<Vec<u8>> {
        let mut rest = Bytes(list);
        rest.byte()?;
        let number = rest.varint()?;
        fs::read(blobs.join(format!("{database:x}/{:02x}/{number:x}", number >> 8 & 0xff))).ok()
    }

    pub fn read(store: &Path) -> Result<Found, String> {
        let mut all = Entries::new();
        for path in children(store) {
            let kind = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
            if !matches!(kind, "log" | "ldb" | "sst") {
                continue;
            }
            let file = fs::read(&path).map_err(|e| e.to_string())?;
            if kind == "log" {
                log(&mut all, &file);
            } else if !file.is_empty() {
                table(&mut all, &file).ok_or_else(|| format!("{} is damaged", path.display()))?;
            }
        }
        let live = |key: &[u8]| all.get(key).and_then(|(_, v)| v.as_deref());
        let database = all.iter().find_map(|(key, (_, value))| {
            let rest = &mut Bytes(key.strip_prefix(&[0, 0, 0, 0, 201])?);
            (rest.text()?, rest.text()?).1.eq(DATABASE).then_some(())?;
            Some(value.as_ref()?.iter().rev().fold(0, |n, b| n << 8 | u64::from(*b)))
        });
        let Some(database) = database else { return Ok(Found::new()) };
        let blobs = store.with_extension("blob");
        let mut found = Found::new();
        for (key, (_, bytes)) in &all {
            let Some(bytes) = bytes else { continue };
            let Some((base, _, VALUES, mut name)) = place(key) else { continue };
            if base != database || name.byte() != Some(1) {
                continue;
            }
            let Some(name) = name.text() else { continue };
            let mut rest = Bytes(bytes);
            if rest.varint().is_none() {
                continue;
            }
            let text = match rest.0 {
                [0xff, 0x11, 1, ..] => {
                    let mut files = key.clone();
                    let sizes = files[0];
                    let at = 1 + usize::from(sizes >> 5 & 7) + 1 + usize::from(sizes >> 2 & 7) + 1;
                    files[at] = FILES as u8;
                    live(&files).and_then(|list| outside(&blobs, database, list)).and_then(|b| value(&b))
                }
                [0xff, 0x11, 2, packed @ ..] => snap::raw::Decoder::new().decompress_vec(packed).ok().and_then(|b| value(&b)),
                plain => value(plain),
            };
            match text {
                Some(text) => drop(found.insert(name, text)),
                None => crate::logger::log("warn", &format!("The older Riff's {name} could not be read")),
            }
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn real(name: &str) -> Found {
        let Some(dir) = std::env::var_os(name) else { return Found::new() };
        read(Path::new(&dir)).unwrap()
    }

    #[test]
    fn a_real_chromium_profile_is_read() {
        let found = real("RIFF_TEST_CHROMIUM");
        if found.is_empty() {
            return;
        }
        let text = |key: &str| found.get(key).map(String::as_str);
        assert_eq!((text("latin"), text("late"), text("empty")), (Some("last value"), Some("written after restart"), Some("")));
        assert_eq!((text("cafe"), text("cyr")), (Some("caf\u{e9} \u{fc}"), Some("Привет, мир")));
        assert_eq!((text("gone"), text("fill3")), (None, None));
        assert!(text("mid") == Some(&"ab".repeat(20000)) && text("bigcyr") == Some(&"Мир ".repeat(30000)));
        assert!(serde_json::from_str::<Value>(text("big").unwrap()).is_ok());
        assert_eq!((text("huge").unwrap().len(), text("huge2").unwrap().len()), (2_500_000, 300_000));
        assert_eq!((0..150).filter(|n| found.get(&format!("fill{n}")).is_some_and(|v| v.len() == 60000)).count(), 149);
    }

    #[test]
    fn a_real_webkit_profile_is_read() {
        let found = real("RIFF_TEST_WEBKIT");
        if !found.is_empty() {
            assert_eq!(found["riff_app_icon"], "riff-rust-mark.svg");
            assert!(serde_json::from_str::<Value>(&found["riff_trending_curated_v1"]).is_ok());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn webkit_text_is_decoded() {
        assert_eq!(webkit::key_text(&[0, 0x60, 2, 0, 0, 0, b'h', 0, b'i', 0]).as_deref(), Some("hi"));
        assert_eq!(webkit::value_text(&[15, 0, 0, 0, 16, 2, 0, 0, 0x80, b'o', 0xe9]).as_deref(), Some("o\u{e9}"));
        assert_eq!(webkit::value_text(&[15, 0, 0, 0, 16, 1, 0, 0, 0, 0x1f, 0x04]).as_deref(), Some("П"));
        assert_eq!(webkit::value_text(&[15, 0, 0, 0, 16, 9, 0, 0, 0x80, b'o']), None);
    }

    #[test]
    fn caches_are_left_behind_and_new_choices_stay() {
        let mut all = Map::new();
        all.insert("riff_discord_rpc".into(), "false".into());
        all.insert("devsize_playlists".into(), "[]".into());
        let found = [("riff_discord_rpc", "true"), ("devsize_playlists", "[1]"), ("riff_lottie_lib_cache", "x"), ("riff_i18n_de", "x")];
        merge(&mut all, found.map(|(k, v)| (k.to_string(), v.to_string())).into());
        assert_eq!(Value::Object(all), serde_json::json!({ "riff_discord_rpc": "false", "devsize_playlists": "[1]" }));
    }
}
