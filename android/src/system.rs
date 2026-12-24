use gpui_mobile::android::jni::{activity, find_app_class, get_string, with_env};
use jni::objects::JValue;
use jni::{jni_sig, jni_str};
use serde_json::Value;
use std::ffi::c_void;
use std::sync::OnceLock;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

const SERVICE: &str = "io.github.arzenoxw8.riff.PlaybackService";
const TOOLS: &str = "io.github.arzenoxw8.riff.PhoneTools";
const MUSIC: &str = "io.github.arzenoxw8.riff.PhoneMusic";

static ASKS: OnceLock<UnboundedSender<Ask>> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ask {
    Pause,
    Play,
    Next,
    Previous,
    Seek(f64),
    Like,
    Hidden,
    MusicAllowed(bool),
    Keyboard(f32),
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_arzenoxw8_riff_PlaybackService_nativeTell(_: *mut c_void, _: *mut c_void, what: i32, value: i64) {
    let ask = match what {
        0 => Ask::Pause,
        1 => Ask::Play,
        2 => Ask::Next,
        3 => Ask::Previous,
        4 => Ask::Seek(value as f64 / 1000.0),
        5 => Ask::Like,
        6 => Ask::Hidden,
        7 => Ask::MusicAllowed(value == 1),
        8 => Ask::Keyboard(value as f32),
        _ => return,
    };
    if let Some(asks) = ASKS.get() {
        let _ = asks.send(ask);
    }
}

pub fn listen() -> UnboundedReceiver<Ask> {
    let (send, inbox) = unbounded_channel();
    let _ = ASKS.set(send);
    inbox
}

fn report(result: Result<(), String>) {
    if let Err(problem) = result {
        log::error!("android: {problem}");
    }
}

#[derive(Clone, PartialEq, Default)]
pub struct Shown {
    pub title: String,
    pub artist: String,
    pub duration: i64,
    pub playing: bool,
    pub liked: bool,
}

pub fn show(now: &Shown, position: i64) {
    report(with_env(|env| {
        let activity = activity(env)?;
        let class = find_app_class(env, SERVICE)?;
        let title = env.new_string(&now.title).map_err(|e| e.to_string())?;
        let artist = env.new_string(&now.artist).map_err(|e| e.to_string())?;
        let args = [
            JValue::Object(&activity),
            JValue::Object(&title),
            JValue::Object(&artist),
            JValue::Long(now.duration),
            JValue::Long(position),
            JValue::Bool(now.playing),
            JValue::Bool(now.liked),
        ];
        let sig = jni_sig!("(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;JJZZ)V");
        env.call_static_method(&class, jni_str!("update"), sig, &args).map(|_| ()).map_err(|e| {
            env.exception_clear();
            e.to_string()
        })
    }));
}

pub fn picture(bytes: &[u8]) {
    report(with_env(|env| {
        let class = find_app_class(env, SERVICE)?;
        let bytes = env.byte_array_from_slice(bytes).map_err(|e| e.to_string())?;
        env.call_static_method(&class, jni_str!("setArt"), jni_sig!("([B)V"), &[JValue::Object(&bytes)]).map(|_| ()).map_err(|e| {
            env.exception_clear();
            e.to_string()
        })
    }));
}

pub fn may_read_music() -> bool {
    let asked = with_env(|env| {
        let activity = activity(env)?;
        let class = find_app_class(env, MUSIC)?;
        let answer = env.call_static_method(&class, jni_str!("ask"), jni_sig!("(Landroid/app/Activity;)Z"), &[JValue::Object(&activity)]);
        answer.and_then(|v| v.z()).map_err(|e| {
            env.exception_clear();
            e.to_string()
        })
    });
    asked.inspect_err(|problem| log::error!("android: {problem}")).unwrap_or(false)
}

pub fn phone_music() -> Value {
    let found = with_env(|env| {
        let activity = activity(env)?;
        let class = find_app_class(env, MUSIC)?;
        let sig = jni_sig!("(Landroid/app/Activity;)Ljava/lang/String;");
        let text = env.call_static_method(&class, jni_str!("list"), sig, &[JValue::Object(&activity)]).and_then(|v| v.l()).map_err(|e| {
            env.exception_clear();
            e.to_string()
        })?;
        Ok(get_string(env, &text))
    });
    found.inspect_err(|problem| log::error!("android: {problem}")).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(Value::Null)
}

pub fn save(name: &str, bytes: &[u8]) -> Result<(), String> {
    let problem = with_env(|env| {
        let activity = activity(env)?;
        let class = find_app_class(env, TOOLS)?;
        let name = env.new_string(name).map_err(|e| e.to_string())?;
        let bytes = env.byte_array_from_slice(bytes).map_err(|e| e.to_string())?;
        let sig = jni_sig!("(Landroid/app/Activity;Ljava/lang/String;[B)Ljava/lang/String;");
        let args = [JValue::Object(&activity), JValue::Object(&name), JValue::Object(&bytes)];
        let answer = env.call_static_method(&class, jni_str!("save"), sig, &args).and_then(|v| v.l()).map_err(|e| {
            env.exception_clear();
            e.to_string()
        })?;
        Ok(get_string(env, &answer))
    })?;
    if problem.is_empty() { Ok(()) } else { Err(problem) }
}

fn switch(name: &'static jni::strings::JNIStr, on: bool) {
    report(with_env(|env| {
        let activity = activity(env)?;
        let class = find_app_class(env, TOOLS)?;
        let args = [JValue::Object(&activity), JValue::Bool(on)];
        env.call_static_method(&class, name, jni_sig!("(Landroid/app/Activity;Z)V"), &args).map(|_| ()).map_err(|e| {
            env.exception_clear();
            e.to_string()
        })
    }));
}

pub fn bright(on: bool) {
    switch(jni_str!("bright"), on);
}

pub fn hear(on: bool) {
    switch(jni_str!("hear"), on);
}

pub fn device() -> (bool, bool) {
    let found = with_env(|env| {
        let activity = activity(env)?;
        let class = find_app_class(env, TOOLS)?;
        let answer = env.call_static_method(&class, jni_str!("device"), jni_sig!("(Landroid/app/Activity;)I"), &[JValue::Object(&activity)]);
        answer.and_then(|v| v.i()).map_err(|e| {
            env.exception_clear();
            e.to_string()
        })
    });
    let bits = found.inspect_err(|problem| log::error!("android: {problem}")).unwrap_or(0);
    (bits & 1 != 0, bits & 2 != 0)
}
