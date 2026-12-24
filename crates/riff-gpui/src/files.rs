use crate::track::Track;
use crate::ui::{ask_sure, core, toast};
use crate::{net, updater};
use gpui::{App, ClipboardItem, PathPromptOptions};
use riff_core::{account, local_media, logger, paths};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

pub fn pick(folders: bool, multiple: bool, prompt: &'static str, cx: &mut App, done: impl FnOnce(Vec<PathBuf>, &mut App) + 'static) {
    let asked = cx.prompt_for_paths(PathPromptOptions { files: !folders, directories: folders, multiple, prompt: Some(prompt.into()) });
    cx.spawn(async move |cx| match asked.await {
        Ok(Ok(Some(picked))) if !picked.is_empty() => cx.update(|cx| done(picked, cx)),
        Ok(Err(problem)) => cx.update(|cx| toast(format!("The file window could not be opened: {problem}"), cx)),
        _ => {}
    })
    .detach();
}

#[cfg(phone)]
fn save(name: &'static str, bytes: Vec<u8>, cx: &mut App) {
    let text = match crate::system::save(name, &bytes) {
        Ok(()) => format!("Saved to Download/{name}"),
        Err(problem) => format!("Could not save the file: {problem}"),
    };
    toast(text, cx);
}

fn lasting(path: &Path) -> PathBuf {
    if !cfg!(phone) {
        return path.into();
    }
    let dir = paths::DATA_DIR.join("pictures");
    let name = path.extension().map_or_else(|| crate::store::unique("pic"), |ext| format!("{}.{}", crate::store::unique("pic"), ext.to_string_lossy()));
    let kept = dir.join(name);
    match std::fs::create_dir_all(&dir).and_then(|_| std::fs::copy(path, &kept)) {
        Ok(_) => kept,
        Err(_) => path.into(),
    }
}

#[cfg(not(phone))]
fn save(name: &'static str, bytes: Vec<u8>, cx: &mut App) {
    let asked = cx.prompt_for_new_path(&paths::home(), Some(name));
    cx.spawn(async move |cx| {
        let text = match asked.await {
            Ok(Ok(Some(path))) => match std::fs::write(&path, bytes) {
                Ok(()) => format!("Saved to {}", path.display()),
                Err(problem) => format!("Could not save the file: {problem}"),
            },
            Ok(Err(problem)) => format!("The file window could not be opened: {problem}"),
            _ => return,
        };
        cx.update(|cx| toast(text, cx));
    })
    .detach();
}

#[cfg(phone)]
pub fn add_music(_: bool, cx: &mut App) {
    if !crate::system::may_read_music() {
        return;
    }
    toast(format!("Reading the music on {}…", crate::widgets::here()), cx);
    cx.spawn(async move |cx| {
        let found = cx.background_executor().spawn(async { crate::system::phone_music() }).await;
        let found = Track::list(&found);
        cx.update(|cx| {
            let added = core(cx).store.update(cx, |s, cx| s.add_local(found, cx));
            crate::ui::shell(cx, |s, cx| s.renew(cx));
            toast(if added == 0 { "No new songs were found".into() } else { format!("Added {added} songs to My files") }, cx);
        });
    })
    .detach();
}

#[cfg(not(phone))]
pub fn add_music(folders: bool, cx: &mut App) {
    let prompt = if folders { "Add folder" } else { "Add files" };
    pick(folders, true, prompt, cx, move |picked, cx| {
        toast("Reading your files…", cx);
        cx.spawn(async move |cx| {
            let found = net::run(async move {
                let files = if folders {
                    let mut files = Vec::new();
                    picked.iter().for_each(|dir| local_media::scan(dir, &mut files));
                    files
                } else {
                    picked.into_iter().filter(|f| riff_core::server::downloads::is_audio(f)).collect()
                };
                local_media::describe(files).await
            });
            let found = Track::list(&found.await.unwrap_or_default());
            cx.update(|cx| {
                let added = core(cx).store.update(cx, |s, cx| s.add_local(found, cx));
                toast(if added == 0 { "No new songs were found".into() } else { format!("Added {added} songs to My files") }, cx);
            });
        })
        .detach();
    });
}

pub fn export_playlists(cx: &mut App) {
    let store = core(cx).store;
    let playlists: Value = store.read(cx).playlists.iter().map(|p| p.write()).collect();
    let text = serde_json::to_vec_pretty(&json!({ "app": "Riff", "playlists": playlists })).unwrap_or_default();
    save("riff-playlists.json", text, cx);
}

fn playlists_in(data: &Value) -> Vec<(String, Vec<crate::track::Song>)> {
    let list = [data, &data["playlists"]].into_iter().find_map(Value::as_array).cloned().unwrap_or_else(|| vec![data.clone()]);
    list.iter()
        .filter_map(|p| {
            let name = [&p["name"], &p["title"]].into_iter().find_map(Value::as_str).filter(|n| !n.trim().is_empty())?;
            Some((name.to_string(), Track::list(&p["tracks"])))
        })
        .collect()
}

pub fn import_playlists(cx: &mut App) {
    pick(false, true, "Import playlists", cx, |picked, cx| {
        let mut count = 0;
        for path in picked {
            let data = std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or(Value::Null);
            for (name, tracks) in playlists_in(&data) {
                core(cx).store.update(cx, |s, cx| s.create_playlist(&name, tracks, Map::new(), cx));
                count += 1;
            }
        }
        toast(if count == 0 { "No playlists were found in that file".into() } else { format!("Imported {count} playlists") }, cx);
    });
}

pub fn export_account(cx: &mut App) {
    let values = core(cx).store.update(cx, |s, _| s.all());
    match account::encrypt(&json!({ "app": "Riff", "version": "1.0", "exportedAt": crate::store::now(), "localStorage": values })) {
        Ok(bytes) => save("riff-account.rfacc", bytes, cx),
        Err(problem) => toast(format!("Could not export: {problem}"), cx),
    }
}

pub fn import_account(cx: &mut App) {
    pick(false, false, "Import Riff account", cx, |picked, cx| {
        let read = std::fs::read(&picked[0]).map_err(|e| e.to_string()).and_then(|bytes| account::decrypt(&bytes));
        let values = match read.map(|mut data| data["localStorage"].take()) {
            Ok(Value::Object(values)) if !values.is_empty() => values,
            Ok(_) => return toast("That file has no Riff account in it", cx),
            Err(problem) => return toast(format!("Could not read that file: {problem}"), cx),
        };
        let detail = "Your songs, playlists and settings here are replaced by the ones in the file. A copy of the current ones is kept next to Riff's data.";
        ask_sure("Import this account?", detail, "Import", move |cx| {
            let values = values.clone();
            match core(cx).store.update(cx, |s, cx| s.adopt(values, cx)) {
                Ok(()) => toast("Account imported. Restart Riff to use every setting.", cx),
                Err(problem) => toast(format!("Nothing was changed: {problem}"), cx),
            }
        }, cx);
    });
}

pub fn set_avatar(url: &str, cx: &mut App) {
    core(cx).store.update(cx, |s, cx| s.set("riff_user_avatar", url, cx));
    crate::ui::shell(cx, |_, cx| cx.notify());
}

pub fn choose_avatar(cx: &mut App) {
    pick(false, false, "Choose a picture", cx, |picked, cx| {
        let path = &picked[0];
        match image::image_dimensions(path) {
            Ok(_) => set_avatar(&format!("file://{}", lasting(path).display()), cx),
            Err(_) => toast("That file is not a picture Riff can show. Try a JPG, PNG, WebP or GIF.", cx),
        }
    });
}

pub fn choose_backdrop(key: &'static str, cx: &mut App) {
    pick(false, false, "Choose a picture", cx, move |picked, cx| {
        let path = &picked[0];
        if image::image_dimensions(path).is_err() {
            return toast("Riff can show JPG, PNG, WebP and GIF pictures here, but not videos.", cx);
        }
        let url = format!("file://{}", lasting(path).display());
        core(cx).store.update(cx, |s, cx| {
            s.set(key, url, cx);
            let (switch, on) = if key == "riff_bg_url" { ("riff_adv_cover_bg", false) } else { ("riff_adv_banners", true) };
            s.set_flag(switch, on, cx);
        });
        cx.refresh_windows();
    });
}

pub fn choose_downloads(cx: &mut App, done: impl FnOnce(&mut App) + 'static) {
    pick(true, false, "Choose download folder", cx, move |picked, cx| {
        let dir: &Path = &picked[0];
        let text = if !paths::is_writable(dir) {
            "That folder is not writable".into()
        } else {
            match paths::set_download_dir(Some(dir)) {
                Ok(()) => format!("Downloads go to {}", dir.display()),
                Err(problem) => problem.to_string(),
            }
        };
        toast(text, cx);
        done(cx);
    });
}

pub fn copy_diagnostics(cx: &mut App) {
    let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let system = release.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).unwrap_or(std::env::consts::OS).trim_matches('"').to_string();
    let mut lines = vec![format!("Riff {} (GPUI)", updater::VERSION), format!("OS {system} {}", std::env::consts::ARCH), format!("Data {}", paths::DATA_DIR.display())];
    for name in ["yt-dlp", "ffmpeg"] {
        lines.push(format!("{name}: {}", paths::resolve_binary(name).map_or("NOT FOUND".into(), |p| p.display().to_string())));
    }
    lines.push("--- last log lines ---".into());
    lines.extend(logger::tail(60));
    cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\n")));
    toast("Diagnostics copied", cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_files_of_every_shape_are_read() {
        let one = json!({ "name": "A", "tracks": [{ "id": "1", "title": "T", "artist": "X" }] });
        for data in [one.clone(), json!([one.clone()]), json!({ "playlists": [one.clone()] })] {
            let found = playlists_in(&data);
            assert_eq!((found.len(), found[0].0.as_str(), found[0].1.len()), (1, "A", 1));
        }
        assert!(playlists_in(&Value::Null).is_empty());
    }
}
