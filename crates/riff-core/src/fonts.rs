use crate::net::Request;

const LARGEST: usize = 4 * 1024 * 1024;

fn u16_at(font: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_be_bytes(font.get(at..at + 2)?.try_into().ok()?) as usize)
}

fn u32_at(font: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_be_bytes(font.get(at..at + 4)?.try_into().ok()?) as usize)
}

fn table(font: &[u8], tag: &[u8; 4]) -> Option<usize> {
    (0..u16_at(font, 4)?).map(|i| 12 + i * 16).find(|&at| font.get(at..at + 4) == Some(tag)).and_then(|at| u32_at(font, at + 8))
}

pub fn family(font: &[u8]) -> Option<String> {
    let names = table(font, b"name")?;
    let texts = names + u16_at(font, names + 4)?;
    let mut found: Vec<(usize, String)> = Vec::new();
    for at in (0..u16_at(font, names + 2)?).map(|i| names + 6 + i * 12) {
        let (platform, kind) = (u16_at(font, at)?, u16_at(font, at + 6)?);
        let from = texts + u16_at(font, at + 10)?;
        let text = font.get(from..from + u16_at(font, at + 8)?)?;
        if kind == 1 || kind == 16 {
            let text = if platform == 1 {
                text.iter().map(|b| *b as char).collect()
            } else {
                String::from_utf16_lossy(&text.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>())
            };
            found.push((kind * 2 + usize::from(platform != 1), text));
        }
    }
    found.into_iter().filter(|(_, name)| !name.trim().is_empty()).max_by_key(|(rank, _)| *rank).map(|(_, name)| name)
}

pub fn unpack(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() > LARGEST {
        return Err("The font is larger than 4 MB".into());
    }
    let font = match bytes.get(..4) {
        Some(b"wOF2") => wuff::decompress_woff2(bytes).map_err(|e| format!("The font could not be unpacked: {e:?}"))?,
        Some(b"wOFF") => wuff::decompress_woff1(bytes).map_err(|e| format!("The font could not be unpacked: {e:?}"))?,
        Some([0, 1, 0, 0] | b"OTTO" | b"true") => bytes.to_vec(),
        _ => return Err("The file is not a font".into()),
    };
    family(&font).filter(|_| table(&font, b"head").is_some() && table(&font, b"cmap").is_some()).ok_or("The font is damaged")?;
    Ok(font)
}

pub fn resize(mut font: Vec<u8>, percent: f64) -> Vec<u8> {
    if let Some((at, units)) = table(&font, b"head").and_then(|head| Some((head + 18, u16_at(&font, head + 18)?))) {
        let units = (units as f64 * 100.0 / percent.clamp(40.0, 200.0)).round().clamp(16.0, 16384.0) as u16;
        font[at..at + 2].copy_from_slice(&units.to_be_bytes());
    }
    font
}

pub async fn download(links: &[String]) -> Result<Vec<u8>, String> {
    let mut last = "No link worked".to_string();
    for link in links.iter().filter(|l| l.starts_with("https://")) {
        let bytes = match Request::get(link.as_str()).ua("Riff").timeout(15_000).send().await {
            Ok(reply) if reply.ok() => reply.bytes().await.map(|b| b.to_vec()).map_err(|e| format!("{e:?}")),
            Ok(reply) => Err(format!("the server answered {}", reply.status())),
            Err(_) => Err("the server did not answer".into()),
        };
        match bytes.and_then(|b| unpack(&b)) {
            Ok(font) => return Ok(font),
            Err(problem) => last = problem,
        }
    }
    Err(format!("The font could not be loaded: {last}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const INTER: &[u8] = include_bytes!("../../riff-gpui/assets/fonts/InterDisplay-Regular.otf");

    fn woff(font: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let count = u16_at(font, 4).unwrap();
        let (mut entries, mut data) = (Vec::new(), Vec::new());
        for at in (0..count).map(|i| 12 + i * 16) {
            let (from, size) = (u32_at(font, at + 8).unwrap(), u32_at(font, at + 12).unwrap());
            let mut packer = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            packer.write_all(&font[from..from + size]).unwrap();
            let packed = packer.finish().unwrap();
            let packed = if packed.len() < size { packed } else { font[from..from + size].to_vec() };
            entries.extend_from_slice(&font[at..at + 4]);
            for n in [44 + count * 20 + data.len(), packed.len(), size] {
                entries.extend_from_slice(&(n as u32).to_be_bytes());
            }
            entries.extend_from_slice(&font[at + 4..at + 8]);
            data.extend(packed);
            data.resize(data.len().next_multiple_of(4), 0);
        }
        let mut out = b"wOFF".to_vec();
        out.extend_from_slice(&font[..4]);
        out.extend_from_slice(&((44 + entries.len() + data.len()) as u32).to_be_bytes());
        out.extend_from_slice(&(count as u16).to_be_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&(font.len().next_multiple_of(4) as u32).to_be_bytes());
        out.resize(44, 0);
        out.extend(entries);
        out.extend(data);
        out
    }

    #[test]
    fn web_fonts_are_unpacked() {
        assert_eq!(family(INTER).unwrap(), "Inter Display");
        let font = unpack(&woff(INTER)).unwrap();
        assert_eq!(family(&font).unwrap(), "Inter Display");
        if let Some(path) = std::env::var_os("RIFF_TEST_WOFF2") {
            println!("{}", family(&unpack(&std::fs::read(path).unwrap()).unwrap()).unwrap());
        }
    }

    #[test]
    fn a_size_changes_only_the_scale() {
        let units = |f: &[u8]| u16_at(f, table(f, b"head").unwrap() + 18).unwrap();
        let small = resize(INTER.to_vec(), 50.0);
        assert_eq!((units(&small), small.len()), (units(INTER) * 2, INTER.len()));
    }

    #[test]
    fn other_files_are_refused() {
        for bad in [&b""[..], b"<html></html>", b"wOF2 but not really", b"OTTO\0\x09"] {
            assert!(unpack(bad).is_err());
        }
    }
}
