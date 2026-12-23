use crate::cache::lock;
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::prelude::{Engine, BASE64_STANDARD};
use rand::RngCore;
use std::sync::Mutex;

static CIPHER: Mutex<Option<Aes256Gcm>> = Mutex::new(None);

fn keyring_key(create: bool) -> Option<Vec<u8>> {
    let entry = keyring::Entry::new("Riff", "storage-key").ok()?;
    match entry.get_password() {
        Ok(text) => BASE64_STANDARD.decode(text).ok().filter(|k| k.len() == 32),
        Err(keyring::Error::NoEntry) if create => {
            let mut key = vec![0u8; 32];
            rand::thread_rng().fill_bytes(&mut key);
            entry.set_password(&BASE64_STANDARD.encode(&key)).ok()?;
            Some(key)
        }
        Err(_) => None,
    }
}

async fn cipher(create: bool) -> Option<Aes256Gcm> {
    if let Some(ready) = lock(&CIPHER).clone() {
        return Some(ready);
    }
    let key = tokio::task::spawn_blocking(move || keyring_key(create)).await.ok()??;
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key));
    *lock(&CIPHER) = Some(cipher.clone());
    Some(cipher)
}

fn seal_with(cipher: &Aes256Gcm, text: &str) -> Option<Vec<u8>> {
    let mut nonce = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce);
    let body = cipher.encrypt(Nonce::from_slice(&nonce), text.as_bytes()).ok()?;
    Some([nonce.as_slice(), &body].concat())
}

fn open_with(cipher: &Aes256Gcm, sealed: &[u8]) -> Option<String> {
    let (nonce, body) = sealed.split_at_checked(12)?;
    String::from_utf8(cipher.decrypt(Nonce::from_slice(nonce), body).ok()?).ok()
}

pub async fn available() -> bool {
    cipher(true).await.is_some()
}

pub async fn seal(text: &str) -> Option<Vec<u8>> {
    seal_with(&cipher(true).await?, text)
}

pub async fn open(sealed: &[u8]) -> Option<String> {
    open_with(&cipher(false).await?, sealed)
}

#[cfg(unix)]
pub fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    file.write_all(bytes)?;
    std::fs::rename(tmp, path)
}

#[cfg(not(unix))]
pub fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&[7; 32]));
        let mut sealed = seal_with(&cipher, "secret").unwrap();
        assert_eq!(open_with(&cipher, &sealed).as_deref(), Some("secret"));
        sealed[15] ^= 1;
        assert!(open_with(&cipher, &sealed).is_none());
    }
}
