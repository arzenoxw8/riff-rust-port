use futures_util::future::BoxFuture;
use super::reply::Reply;
use super::request::Req;
use super::store::hex;
use super::youtube::or_str;
use crate::js::{self, encode_component, Js};
use crate::net::Request;
use md5::{Digest, Md5};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const KEY: &str = "4b4f73bda181868353f9b438604adf52";
const SECRET: &str = "716cc0a784bb62835de5bd674e65eb57";

fn sign(params: &BTreeMap<&str, String>, secret: &str) -> String {
    let text: String = params.iter().map(|(k, v)| format!("{k}{v}")).collect();
    hex(&Md5::digest(format!("{text}{secret}").as_bytes()))
}

async fn call(mut params: BTreeMap<&str, String>, secret: &str, get: bool) -> Value {
    let signature = sign(&params, secret);
    params.insert("api_sig", signature);
    params.insert("format", "json".into());
    let body = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(&params).finish();
    let base = "https://ws.audioscrobbler.com/2.0/";
    let request = if get { Request::get(format!("{base}?{body}")) } else { Request::post_form(base, body) };
    match request.ua("Riff-Desktop-Player/43.0").timeout(10_000).send().await {
        Ok(res) => res.json().await.unwrap_or_else(|_| json!({ "error": 1, "message": "Invalid Last.fm response" })),
        Err(message) => json!({ "error": 1, "message": message }),
    }
}

fn session(r: &Value) -> Reply {
    Reply::ok(json!({
        "success": r.at("session.key").truthy(),
        "sessionKey": r.at("session.key").string_or_empty(),
        "username": r.at("session.name").string_or_empty(),
        "error": r.at("message").string_or_empty()
    }))
}

pub fn handle(req: &mut Req) -> BoxFuture<'_, Reply> {
    Box::pin(async move {
        let body = if req.is_post() { req.payload().await.unwrap_or_default() } else { Value::Null };
        let field = |name: &str| js::trim(&body.at(name).string_or_empty()).to_string();
        let (mut key, mut secret) = (field("apiKey"), field("apiSecret"));
        if key.is_empty() || secret.is_empty() {
            (key, secret) = (KEY.into(), SECRET.into());
        }
        let params = |method: &str| BTreeMap::from([("method", method.to_string()), ("api_key", key.clone())]);
        let raw = |name: &str| body.at(name).string_or_empty();
        match req.path.as_str() {
            "/api/lastfm/token" => {
                let r = call(params("auth.getToken"), &secret, true).await;
                let token = r.at("token").string_or_empty();
                let url = format!(
                    "https://www.last.fm/api/auth/?api_key={}&token={}",
                    encode_component(&key),
                    encode_component(&token)
                );
                Reply::ok(json!({
                    "success": !token.is_empty(),
                    "token": token,
                    "authUrl": if token.is_empty() { "" } else { &url },
                    "error": r.at("message").string_or_empty()
                }))
            }
            "/api/lastfm/session" => {
                let mut p = params("auth.getSession");
                p.insert("token", raw("token"));
                session(&call(p, &secret, true).await)
            }
            "/api/lastfm/mobile-session" => {
                let mut p = params("auth.getMobileSession");
                p.insert("username", field("username"));
                p.insert("password", raw("password"));
                session(&call(p, &secret, false).await)
            }
            path @ ("/api/lastfm/now-playing" | "/api/lastfm/scrobble") => {
                if ["sk", "artist", "track"].iter().any(|k| raw(k).is_empty()) {
                    return Reply::fail(200, "Missing sk/artist/track");
                }
                let scrobble = path.ends_with("scrobble");
                let mut p = params(if scrobble { "track.scrobble" } else { "track.updateNowPlaying" });
                let names = if scrobble {
                    ["artist[0]", "track[0]", "album[0]", "duration[0]"]
                } else {
                    ["artist", "track", "album", "duration"]
                };
                p.insert("sk", raw("sk"));
                p.insert(names[0], raw("artist"));
                p.insert(names[1], raw("track"));
                if !raw("album").is_empty() {
                    p.insert(names[2], raw("album"));
                }
                let duration = body.at("duration").number_or_zero();
                if duration > 0.0 {
                    p.insert(names[3], js::number_to_string(js::math_round(duration)));
                }
                if scrobble {
                    p.insert("timestamp[0]", or_str(body.at("timestamp"), (js::now_ms() / 1000).to_string()));
                }
                let r = call(p, &secret, false).await;
                Reply::ok(json!({
                    "success": !r.at("error").truthy(), "data": r, "error": r.at("message").string_or_empty()
                }))
            }
            _ => Reply::new(404, "text/plain", "Not found"),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_sorted_parameters() {
        let p = BTreeMap::from([("method", "a".to_string()), ("api_key", "k".to_string())]);
        assert_eq!(sign(&p, "s"), hex(&Md5::digest(b"api_keykmethodas")));
    }
}
