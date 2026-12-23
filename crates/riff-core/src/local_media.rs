use crate::jre;
use crate::js::{self, Js};
use crate::paths::{resolve_binary, user_data_dir, LIBRARY_DIR};
use crate::process;
use md5::{Digest, Md5};
use serde_json::{json, Value};
use sha1::Sha1;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;
use url::Url;

const IMPORTED: [&str; 10] = ["mp3", "wav", "flac", "opus", "ogg", "oga", "m4a", "aac", "webm", "weba"];
pub const PLAYABLE: [&str; 8] = ["mp3", "flac", "wav", "ogg", "m4a", "aac", "opus", "wma"];
const MAX_TAG: usize = 12 * 1024 * 1024;

fn hex(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn file_url(path: &Path) -> String {
    Url::from_file_path(path).map(String::from).unwrap_or_default()
}

pub fn import(picked: &[PathBuf]) -> std::io::Result<Value> {
    let mut sources = Vec::new();
    for path in picked {
        if path.is_dir() {
            let mut files: Vec<PathBuf> = fs::read_dir(path)?.flatten().map(|e| e.path()).collect();
            files.sort();
            sources.extend(files.into_iter().filter(|f| f.is_file() && IMPORTED.contains(&extension(f).as_str())));
        } else {
            sources.push(path.clone());
        }
    }
    fs::create_dir_all(&*LIBRARY_DIR)?;
    let mut out = Vec::new();
    for source in sources {
        let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let ext = extension(&source);
        let hash = hex(Sha1::digest(format!("{name}{}", fs::metadata(&source)?.len())));
        let id = format!("local_{}", &hash[..12]);
        let file = format!("{id}.{ext}");
        let target = LIBRARY_DIR.join(&file);
        if !target.exists() {
            fs::copy(&source, target)?;
        }
        out.push(json!({ "id": id, "file": file, "ext": ext, "name": stem(&source) }));
    }
    Ok(Value::Array(out))
}

pub fn scan(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => scan(&entry.path(), out),
            Ok(kind) if kind.is_file() && PLAYABLE.contains(&extension(&entry.path()).as_str()) => out.push(entry.path()),
            _ => {}
        }
    }
}

#[derive(Default)]
struct Tags {
    title: String,
    artist: String,
    album: String,
    number: i64,
    duration: f64,
}

fn fill(slot: &mut String, value: impl Into<String>) {
    if slot.is_empty() {
        *slot = value.into();
    }
}

impl Tags {
    fn track(&mut self, text: &str) {
        if self.number == 0 {
            self.number = text.split('/').next().and_then(js::parse_int).unwrap_or(0);
        }
    }

    fn length(&mut self, seconds: f64) {
        if self.duration == 0.0 && seconds > 0.0 {
            self.duration = seconds;
        }
    }
}

fn synchsafe(b: &[u8]) -> usize {
    b[..4].iter().fold(0, |n, x| (n << 7) | usize::from(*x))
}

fn be32(b: &[u8]) -> usize {
    b[..4].iter().fold(0, |n, x| (n << 8) | usize::from(*x))
}

fn utf16(bytes: &[u8], big: bool) -> String {
    let unit = |c: &[u8]| if big { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) };
    String::from_utf16_lossy(&bytes.chunks_exact(2).map(unit).collect::<Vec<_>>())
}

fn id3_text(frame: &[u8]) -> String {
    let Some((encoding, data)) = frame.split_first().filter(|(_, d)| !d.is_empty()) else { return String::new() };
    let text = match encoding {
        0 => data.iter().map(|b| char::from(*b)).collect(),
        1 => match data {
            [0xfe, 0xff, rest @ ..] => utf16(rest, true),
            [0xff, 0xfe, rest @ ..] => utf16(rest, false),
            rest => utf16(rest, false),
        },
        2 => utf16(data, true),
        _ => String::from_utf8_lossy(data).into_owned(),
    };
    js::trim(text.trim_matches(['\u{feff}', '\0'])).to_string()
}

fn id3_picture(frame: &[u8]) -> Option<&[u8]> {
    let encoding = *frame.first()?;
    let mut at = 1 + frame[1..].iter().position(|b| *b == 0)? + 2;
    if encoding == 1 || encoding == 2 {
        while at + 1 < frame.len() && frame[at..at + 2] != [0, 0] {
            at += 2;
        }
        at += 2;
    } else {
        at += frame.get(at..)?.iter().position(|b| *b == 0)? + 1;
    }
    frame.get(at..).filter(|image| image.len() > 32)
}

fn read_id3(file: &mut File, header: [u8; 10], cover: &Path, tags: &mut Tags) -> Option<()> {
    let (version, flags) = (header[3], header[5]);
    let mut tag = Vec::new();
    file.take(synchsafe(&header[6..]).min(MAX_TAG) as u64).read_to_end(&mut tag).ok()?;
    let mut at = 0;
    if flags & 0x40 != 0 && tag.len() >= 4 {
        at = match version {
            4 => synchsafe(&tag),
            3 => 4 + be32(&tag),
            _ => 0,
        };
    }
    while at + 10 <= tag.len() {
        let id = &tag[at..at + 4];
        if !id.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
            break;
        }
        let size = if version == 4 { synchsafe(&tag[at + 4..]) } else { be32(&tag[at + 4..]) };
        let id = id.to_vec();
        at += 10;
        if size == 0 || at + size > tag.len() {
            break;
        }
        let frame = &tag[at..at + size];
        match id.as_slice() {
            b"TIT2" => fill(&mut tags.title, id3_text(frame)),
            b"TPE1" | b"TPE2" => fill(&mut tags.artist, id3_text(frame)),
            b"TALB" => fill(&mut tags.album, id3_text(frame)),
            b"TRCK" => tags.track(&id3_text(frame)),
            b"TLEN" => tags.length(js::parse_int(&id3_text(frame)).unwrap_or(0) as f64 / 1000.0),
            b"APIC" if !cover.exists() => {
                if let Some(image) = id3_picture(frame) {
                    let _ = fs::write(cover, image);
                }
            }
            _ => {}
        }
        at += size;
    }
    Some(())
}

fn vorbis_comments(block: &[u8], tags: &mut Tags) -> Option<()> {
    let le32 = |at: usize| block.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let mut at = 4 + le32(0)?;
    let count = le32(at)?;
    at += 4;
    for _ in 0..count {
        let length = le32(at)?;
        let comment = String::from_utf8_lossy(block.get(at + 4..at + 4 + length)?).into_owned();
        at += 4 + length;
        let Some((key, value)) = comment.split_once('=') else { continue };
        let value = js::trim(value);
        match key.to_uppercase().as_str() {
            "TITLE" => fill(&mut tags.title, value),
            "ARTIST" => fill(&mut tags.artist, value),
            "ALBUM" => fill(&mut tags.album, value),
            "TRACKNUMBER" => tags.track(value),
            _ => {}
        }
    }
    Some(())
}

fn flac_picture(block: &[u8]) -> Option<&[u8]> {
    let size = |at: usize| block.get(at..at + 4).map(be32);
    let mut at = 8 + size(4)?;
    at += 4 + size(at)? + 16;
    let length = size(at)?;
    block.get(at + 4..at + 4 + length).filter(|p| !p.is_empty())
}

fn read_flac(file: &mut File, cover: &Path, tags: &mut Tags) -> Option<()> {
    let mut at = 4u64;
    loop {
        let mut head = [0u8; 4];
        file.seek(SeekFrom::Start(at)).ok()?;
        file.read_exact(&mut head).ok()?;
        let length = usize::from(head[1]) << 16 | usize::from(head[2]) << 8 | usize::from(head[3]);
        let kind = head[0] & 0x7f;
        if matches!(kind, 0 | 4 | 6) {
            let mut block = Vec::new();
            file.by_ref().take(length.min(MAX_TAG) as u64).read_to_end(&mut block).ok()?;
            match kind {
                0 if block.len() >= 18 => {
                    let rate = be32(&[0, block[10], block[11], block[12]]) >> 4;
                    let samples = (u64::from(block[13] & 0x0f) << 32) | be32(&block[14..]) as u64;
                    if rate > 0 {
                        tags.length(samples as f64 / rate as f64);
                    }
                }
                4 => {
                    vorbis_comments(&block, tags);
                }
                6 if !cover.exists() => {
                    if let Some(image) = flac_picture(&block) {
                        let _ = fs::write(cover, image);
                    }
                }
                _ => {}
            }
        }
        if head[0] & 0x80 != 0 {
            return Some(());
        }
        at += 4 + length as u64;
    }
}

fn read_tags(path: &Path, cover: &Path) -> Tags {
    let mut tags = Tags::default();
    if let Ok(mut file) = File::open(path) {
        let mut header = [0u8; 10];
        if file.read_exact(&mut header).is_ok() {
            if header.starts_with(b"ID3") {
                read_id3(&mut file, header, cover, &mut tags);
            } else if header.starts_with(b"fLaC") {
                read_flac(&mut file, cover, &mut tags);
            }
        }
    }
    tags
}

async fn probe(path: &str, tags: &mut Tags) -> Option<()> {
    let bin = resolve_binary("ffprobe")?;
    let args = ["-v", "quiet", "-print_format", "json", "-show_format", "-show_streams", path];
    let done = process::run(bin, args, Duration::from_secs(5)).await.ok().filter(|d| d.ok())?;
    let info: Value = serde_json::from_slice(&done.stdout).ok()?;
    let found = |name: &str| {
        let map = info.at("format.tags").as_object()?;
        map.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| js::trim(&v.string()).to_string()).filter(|v| !v.is_empty())
    };
    fill(&mut tags.title, found("title").unwrap_or_default());
    fill(&mut tags.artist, found("artist").or_else(|| found("album_artist")).or_else(|| found("composer")).unwrap_or_default());
    fill(&mut tags.album, found("album").unwrap_or_default());
    tags.track(&found("track").unwrap_or_default());
    tags.length(js::parse_float(info.at("format.duration").text()).unwrap_or(0.0));
    Some(())
}

async fn dump(path: &str, tags: &mut Tags) -> Option<()> {
    let bin = resolve_binary("ffmpeg")?;
    let done = process::run(bin, ["-i", path, "-f", "ffmetadata", "-"], Duration::from_secs(5)).await.ok()?;
    let text = String::from_utf8_lossy(&done.stdout);
    let found = |name: &str| {
        text.lines().filter_map(|l| l.split_once('=')).filter(|(k, v)| js::trim(k).eq_ignore_ascii_case(name) && !js::trim(v).is_empty()).last().map(|(_, v)| js::trim(v).to_string())
    };
    fill(&mut tags.title, found("title").unwrap_or_default());
    fill(&mut tags.artist, found("artist").or_else(|| found("album_artist")).or_else(|| found("composer")).unwrap_or_default());
    fill(&mut tags.album, found("album").unwrap_or_default());
    tags.track(&found("track").unwrap_or_default());
    if let Some(c) = jre!(r"Duration:\s*(\d+):(\d+):([\d.]+)", "i").captures(&done.stderr) {
        tags.length(js::to_number(c.str(1)) * 3600.0 + js::to_number(c.str(2)) * 60.0 + js::to_number(c.str(3)));
    }
    Some(())
}

pub async fn metadata(path: &Path) -> Value {
    let text = path.to_string_lossy().into_owned();
    let covers = user_data_dir().join("local-covers");
    let _ = fs::create_dir_all(&covers);
    let hash = hex(Md5::digest(text.as_bytes()));
    let cover = covers.join(format!("{hash}.jpg"));
    let mut tags = {
        let (path, cover) = (path.to_path_buf(), cover.clone());
        tokio::task::spawn_blocking(move || read_tags(&path, &cover)).await.unwrap_or_default()
    };
    if tags.title.is_empty() || tags.artist.is_empty() || tags.duration == 0.0 {
        probe(&text, &mut tags).await;
    }
    if tags.title.is_empty() || tags.artist.is_empty() || tags.album.is_empty() || tags.duration == 0.0 {
        dump(&text, &mut tags).await;
    }
    if !cover.exists() {
        if let Some(bin) = resolve_binary("ffmpeg") {
            let out = cover.to_string_lossy();
            let args = ["-y", "-i", &text, "-an", "-vcodec", "mjpeg", "-frames:v", "1", &out];
            let _ = process::run(bin, args, Duration::from_secs(5)).await;
        }
    }
    if tags.title.is_empty() {
        let name = stem(path);
        match name.split_once(" - ") {
            Some((artist, title)) => {
                fill(&mut tags.artist, js::trim(artist));
                tags.title = js::trim(title).into();
            }
            None => tags.title = js::trim(&name).into(),
        }
    }
    fill(&mut tags.artist, "Unknown Artist");
    let art = if cover.exists() { file_url(&cover) } else { String::new() };
    json!({
        "id": format!("local_{hash}"),
        "title": tags.title,
        "artist": tags.artist,
        "album": tags.album,
        "trackNumber": tags.number,
        "duration": js::num(js::math_round(tags.duration)),
        "path": text,
        "url": file_url(path),
        "thumbnail": art,
        "cover": art,
        "platform": "local"
    })
}

pub async fn describe(paths: Vec<PathBuf>) -> Value {
    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
        if path.is_file() {
            out.push(metadata(&path).await);
        }
    }
    Value::Array(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_frames() {
        assert_eq!(id3_text(b"\x00Caf\xe9\0"), "Café");
        assert_eq!(id3_text(b"\x01\xff\xfeH\0i\0"), "Hi");
        assert_eq!(id3_text(b"\x02\0H\0i"), "Hi");
        assert_eq!(id3_text("\u{3}Кино".as_bytes()), "Кино");
        assert_eq!(id3_text(b"\x03"), "");
    }

    #[test]
    fn pictures() {
        let image = [7u8; 40];
        let frame = [b"\x00image/jpeg\0\x03cover\0".as_slice(), &image].concat();
        assert_eq!(id3_picture(&frame), Some(image.as_slice()));
        assert_eq!(id3_picture(b"\x00image"), None);
    }
}
