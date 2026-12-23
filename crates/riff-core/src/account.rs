use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use rand::RngCore;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

const HEADER: &[u8] = b"RFAC";

fn cipher() -> Result<Aes256Gcm, String> {
    Aes256Gcm::new_from_slice(&Sha256::digest(b"riff-account-key-v1")).map_err(|e| e.to_string())
}

pub fn encrypt(data: &Value) -> Result<Vec<u8>, String> {
    let text = data.as_str().map_or_else(|| data.to_string(), str::to_string);
    let mut deflate = DeflateEncoder::new(Vec::new(), Compression::default());
    deflate.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    let packed = deflate.finish().map_err(|e| e.to_string())?;
    let mut iv = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut iv);
    let sealed = cipher()?.encrypt(Nonce::from_slice(&iv), packed.as_slice()).map_err(|e| e.to_string())?;
    let (body, tag) = sealed.split_at(sealed.len() - 16);
    Ok([HEADER, &iv, tag, body].concat())
}

pub fn decrypt(file: &[u8]) -> Result<Value, String> {
    if file.len() < 32 {
        return Err("Invalid account file".into());
    }
    if !file.starts_with(HEADER) {
        return Err("Invalid file header".into());
    }
    let sealed = [&file[32..], &file[16..32]].concat();
    let packed = cipher()?
        .decrypt(Nonce::from_slice(&file[4..16]), sealed.as_slice())
        .map_err(|_| "Unsupported state or unable to authenticate data")?;
    let mut text = String::new();
    DeflateDecoder::new(packed.as_slice()).read_to_string(&mut text).map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn round_trip_and_tampering() {
        let data = json!({ "favorites": [{ "title": "Группа крови" }], "n": 3 });
        let mut file = encrypt(&data).unwrap();
        assert_eq!(decrypt(&file).unwrap(), data);
        *file.last_mut().unwrap() ^= 1;
        assert!(decrypt(&file).is_err());
        assert_eq!(decrypt(b"nope").unwrap_err(), "Invalid account file");
        assert_eq!(decrypt(&[0; 40]).unwrap_err(), "Invalid file header");
    }
}
