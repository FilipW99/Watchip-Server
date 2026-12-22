//! Casting end to end against a stand-in Chromecast: a TLS server speaking
//! the Cast protocol the way the Default Media Receiver does. Runs without
//! ffmpeg (the movie is direct played; falling back to an encoded stream
//! then has nothing to fall back to).

use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};

use watchip_server::cast::protocol::{CastMessage, Payload};
use watchip_server::config::Config;

const MEDIA_NS: &str = "urn:x-cast:com.google.cast.media";
const RECEIVER_NS: &str = "urn:x-cast:com.google.cast.receiver";

/// What the stand-in device was asked to do, and how it behaves.
#[derive(Default)]
struct Device {
    /// Every JSON message received, with its namespace.
    received: Vec<(String, Value)>,
    app_running: bool,
    media_session: i64,
    loaded: Option<Value>,
    state: String,
    time: f64,
    active_tracks: Vec<i64>,
    /// Answer LOAD with LOAD_FAILED.
    refuse_loads: bool,
}

impl Device {
    fn media_status(&self, request_id: i64) -> Value {
        json!({
            "type": "MEDIA_STATUS",
            "requestId": request_id,
            "status": [{
                "mediaSessionId": self.media_session,
                "playerState": self.state,
                "currentTime": self.time,
                "activeTrackIds": self.active_tracks,
                "media": self.loaded.clone().unwrap_or(Value::Null),
            }],
        })
    }

    fn receiver_status(&self, request_id: i64) -> Value {
        let apps = if self.app_running {
            json!([{"appId": "CC1AD845", "displayName": "Default Media Receiver",
                    "sessionId": "session-1", "transportId": "transport-1"}])
        } else {
            json!([])
        };
        json!({"type": "RECEIVER_STATUS", "requestId": request_id,
               "status": {"applications": apps, "volume": {"level": 1.0}}})
    }

    fn handle(&mut self, namespace: &str, payload: &Value) -> Option<Value> {
        self.received.push((namespace.to_string(), payload.clone()));
        let id = payload["requestId"].as_i64().unwrap_or(0);
        match (namespace, payload["type"].as_str().unwrap_or_default()) {
            (RECEIVER_NS, "GET_STATUS") => Some(self.receiver_status(id)),
            (RECEIVER_NS, "LAUNCH") => {
                assert_eq!(payload["appId"], "CC1AD845");
                self.app_running = true;
                Some(self.receiver_status(id))
            }
            (RECEIVER_NS, "STOP") => {
                self.app_running = false;
                Some(self.receiver_status(id))
            }
            (MEDIA_NS, "LOAD") => {
                if self.refuse_loads {
                    return Some(json!({"type": "LOAD_FAILED", "requestId": id}));
                }
                self.media_session += 1;
                self.loaded = Some(payload["media"].clone());
                self.time = payload["currentTime"].as_f64().unwrap_or(0.0);
                self.active_tracks = payload["activeTrackIds"]
                    .as_array()
                    .map(|ids| ids.iter().filter_map(Value::as_i64).collect())
                    .unwrap_or_default();
                self.state = "PLAYING".into();
                Some(self.media_status(id))
            }
            (MEDIA_NS, "PAUSE") => {
                self.state = "PAUSED".into();
                Some(self.media_status(id))
            }
            (MEDIA_NS, "PLAY") => {
                self.state = "PLAYING".into();
                Some(self.media_status(id))
            }
            (MEDIA_NS, "SEEK") => {
                self.time = payload["currentTime"].as_f64().unwrap();
                Some(self.media_status(id))
            }
            (MEDIA_NS, "EDIT_TRACKS_INFO") => {
                self.active_tracks = payload["activeTrackIds"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_i64)
                    .collect();
                Some(self.media_status(id))
            }
            (MEDIA_NS, "GET_STATUS") => Some(self.media_status(id)),
            _ => None,
        }
    }
}

type Shared = Arc<Mutex<Device>>;

/// Starts the stand-in device. Messages sent on the returned channel go to
/// Watchip as if from the receiver app (e.g. "the video finished").
async fn fake_chromecast(device: Shared) -> (SocketAddr, mpsc::UnboundedSender<Value>) {
    let key = rcgen::generate_simple_self_signed(vec!["chromecast.local".to_string()]).unwrap();
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![key.cert.der().clone()],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.signing_key.serialize_der())),
        )
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (push, pushed) = mpsc::unbounded_channel::<Value>();
    let pushed = Arc::new(tokio::sync::Mutex::new(pushed));
    tokio::spawn(async move {
        loop {
            let (tcp, _) = listener.accept().await.unwrap();
            let acceptor = acceptor.clone();
            let device = device.clone();
            let pushed = pushed.clone();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let (mut reader, mut writer) = tokio::io::split(tls);
                let (out, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
                tokio::spawn(async move {
                    while let Some(frame) = out_rx.recv().await {
                        if writer.write_all(&frame).await.is_err() {
                            break;
                        }
                    }
                });
                let send = |out: &mpsc::UnboundedSender<Vec<u8>>,
                            source: &str,
                            ns: &str,
                            payload: &Value| {
                    let message =
                        CastMessage::text(source, "sender-watchip", ns, payload.to_string());
                    let _ = out.send(message.frame());
                };
                // Pushed messages come from the receiver app.
                let pusher = out.clone();
                tokio::spawn(async move {
                    let mut pushed = pushed.lock().await;
                    while let Some(payload) = pushed.recv().await {
                        send(&pusher, "transport-1", MEDIA_NS, &payload);
                    }
                });
                loop {
                    let mut len = [0u8; 4];
                    if reader.read_exact(&mut len).await.is_err() {
                        break;
                    }
                    let mut body = vec![0u8; u32::from_be_bytes(len) as usize];
                    reader.read_exact(&mut body).await.unwrap();
                    let message = CastMessage::decode(&body).unwrap();
                    assert_eq!(message.source, "sender-watchip");
                    let Payload::Text(text) = &message.payload else {
                        continue;
                    };
                    let payload: Value = serde_json::from_str(text).unwrap();
                    if payload["type"] == "PING" {
                        send(
                            &out,
                            &message.destination,
                            &message.namespace,
                            &json!({"type": "PONG"}),
                        );
                        continue;
                    }
                    if message.namespace == MEDIA_NS {
                        assert_eq!(
                            message.destination, "transport-1",
                            "media messages go to the app"
                        );
                    }
                    let reply = device.lock().unwrap().handle(&message.namespace, &payload);
                    if let Some(reply) = reply {
                        send(&out, &message.destination, &message.namespace, &reply);
                    }
                }
            });
        }
    });
    (addr, push)
}

async fn spawn(app: Router) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    addr
}

fn write_file(path: &Path, bytes: usize) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, vec![7u8; bytes]).unwrap();
}

struct Client {
    http: reqwest::Client,
    base: String,
    token: Option<String>,
}

impl Client {
    async fn call(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut request = self.http.request(method, format!("{}{}", self.base, path));
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        (
            status,
            response.json::<Value>().await.unwrap_or(Value::Null),
        )
    }

    async fn ok(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Value {
        let (status, value) = self.call(method.clone(), path, body).await;
        assert_eq!(status, 200, "{method} {path}: {value}");
        value
    }
}

/// Waits for the cast's status to reach `state`.
async fn wait_for(client: &Client, device_id: &str, state: &str) -> Value {
    let mut last = Value::Null;
    for _ in 0..100 {
        last = client
            .ok(
                reqwest::Method::GET,
                &format!("/api/cast/devices/{device_id}"),
                None,
            )
            .await;
        if last["state"] == state {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the cast didn't become {state}: {last}");
}

#[tokio::test]
async fn casts_to_a_chromecast() {
    let device: Shared = Arc::default();
    let (device_addr, push) = fake_chromecast(device.clone()).await;

    let data = tempfile::tempdir().unwrap();
    let media = tempfile::tempdir().unwrap();
    let movies = media.path().join("Movies");
    write_file(&movies.join("Heat (1995)/Heat (1995).mp4"), 4096);
    let mut config = Config::default();
    config.server.data_dir = Some(data.path().to_path_buf());
    config.scanner.interval_minutes = 0;
    config.transcode.ffmpeg_path = Some("/nonexistent/ffmpeg".into());
    config.metadata.tmdb_api_url = "http://127.0.0.1:9/none".into();
    let state = watchip_server::build_state(config).await.unwrap();
    let addr = spawn(watchip_server::app(state)).await;
    let mut client = Client {
        http: reqwest::Client::new(),
        base: format!("http://{addr}"),
        token: None,
    };
    let login = client
        .ok(
            reqwest::Method::POST,
            "/api/setup",
            Some(json!({"username": "filip", "password": "secret123"})),
        )
        .await;
    client.token = Some(login["token"].as_str().unwrap().to_string());
    let library = client
        .ok(
            reqwest::Method::POST,
            "/api/libraries",
            Some(json!({"name": "Movies", "kind": "movies", "paths": [movies.to_string_lossy()]})),
        )
        .await;
    let library_id = library["id"].as_i64().unwrap();
    let mut movie_id = 0;
    for _ in 0..100 {
        let page = client
            .ok(
                reqwest::Method::GET,
                &format!("/api/libraries/{library_id}/items"),
                None,
            )
            .await;
        if let Some(id) = page["items"][0]["id"].as_i64() {
            movie_id = id;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(movie_id > 0, "the movie was scanned");

    // A Chromecast added by address under Settings shows up as a device.
    let (status, value) = client
        .call(
            reqwest::Method::PUT,
            "/api/settings",
            Some(json!({"cast_devices": [{"address": "not an address"}]})),
        )
        .await;
    assert_eq!(status, 400, "{value}");
    let settings = client
        .ok(
            reqwest::Method::PUT,
            "/api/settings",
            Some(json!({"cast_devices": [{"address": device_addr.to_string(), "name": "Living room"}]})),
        )
        .await;
    assert_eq!(settings["cast"]["devices"][0]["name"], "Living room");
    let devices = client
        .ok(reqwest::Method::GET, "/api/cast/devices", None)
        .await;
    assert_eq!(devices["enabled"], true);
    assert_eq!(
        devices["discovery"], "off",
        "only `serve` looks on the network"
    );
    let listed = &devices["devices"][0];
    assert_eq!(listed["name"], "Living room");
    assert_eq!(listed["manual"], true);
    let device_id = listed["id"].as_str().unwrap().to_string();

    // Playing: the device gets the original file from the address the
    // browser used, with what to show while it loads.
    let cast = client
        .ok(
            reqwest::Method::POST,
            &format!("/api/cast/devices/{device_id}/play"),
            Some(json!({"item_id": movie_id, "start_secs": 42.0, "origin": "http://media-box.lan:8460"})),
        )
        .await;
    assert_eq!(cast["item_id"], movie_id);
    assert_eq!(cast["state"], "playing", "{cast}");
    assert_eq!(cast["play"]["method"], "direct");
    let session = cast["play"]["session_id"].as_str().unwrap().to_string();
    {
        let device = device.lock().unwrap();
        let media = device.loaded.clone().unwrap();
        assert_eq!(
            media["contentUrl"],
            format!("http://media-box.lan:8460/api/play/{session}/stream")
        );
        assert_eq!(media["contentType"], "video/mp4");
        assert_eq!(media["streamType"], "BUFFERED");
        assert_eq!(media["metadata"]["title"], "Heat");
        assert_eq!(media["metadata"]["subtitle"], "1995");
        let load = device
            .received
            .iter()
            .find(|(_, p)| p["type"] == "LOAD")
            .unwrap();
        assert_eq!(load.1["currentTime"], 42.0);
        assert_eq!(load.1["autoplay"], true);
        assert_eq!(load.1["sessionId"], "session-1");
    }
    // The device can stream it (here from the test's own address).
    let response = reqwest::Client::new()
        .get(format!("http://{addr}/api/play/{session}/stream"))
        .header("Range", "bytes=0-9")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 206);

    let devices = client
        .ok(reqwest::Method::GET, "/api/cast/devices", None)
        .await;
    assert_eq!(devices["devices"][0]["playing"]["item_id"], movie_id);

    // Controls go to the device.
    let paused = client
        .ok(
            reqwest::Method::POST,
            &format!("/api/cast/devices/{device_id}/control"),
            Some(json!({"action": "pause"})),
        )
        .await;
    assert_eq!(paused["state"], "paused");
    let seeked = client
        .ok(
            reqwest::Method::POST,
            &format!("/api/cast/devices/{device_id}/control"),
            Some(json!({"action": "seek", "position_secs": 600.0})),
        )
        .await;
    assert_eq!(seeked["position_secs"], 600.0);
    client
        .ok(
            reqwest::Method::POST,
            &format!("/api/cast/devices/{device_id}/control"),
            Some(json!({"action": "play"})),
        )
        .await;

    // Stopping closes the player on the device, saves where it was, and
    // ends the playback session.
    let stopped = client
        .ok(
            reqwest::Method::POST,
            &format!("/api/cast/devices/{device_id}/control"),
            Some(json!({"action": "stop"})),
        )
        .await;
    assert_eq!(stopped["state"], "stopped");
    assert!(
        stopped["position_secs"].as_f64().unwrap() >= 600.0,
        "{stopped}"
    );
    assert!(
        !device.lock().unwrap().app_running,
        "the receiver app was stopped"
    );
    let item = client
        .ok(
            reqwest::Method::GET,
            &format!("/api/items/{movie_id}"),
            None,
        )
        .await;
    assert!(
        item["watch"]["position_secs"].as_f64().unwrap() >= 600.0,
        "{item}"
    );
    let (status, _) = client
        .call(
            reqwest::Method::GET,
            &format!("/api/play/{session}/stream"),
            None,
        )
        .await;
    assert_eq!(status, 404, "the session ended");

    // Casting again, from a page opened as localhost: the device gets
    // Watchip's own address on the connection to it.
    let cast = client
        .ok(
            reqwest::Method::POST,
            &format!("/api/cast/devices/{device_id}/play"),
            Some(json!({"item_id": movie_id, "origin": "http://localhost:8460"})),
        )
        .await;
    let session = cast["play"]["session_id"].as_str().unwrap().to_string();
    assert_eq!(
        device.lock().unwrap().loaded.clone().unwrap()["contentUrl"],
        format!("http://127.0.0.1:8460/api/play/{session}/stream")
    );

    // Playing to the end marks the movie watched.
    let duration = 6000.0;
    push.send(json!({"type": "MEDIA_STATUS", "requestId": 0, "status": [{
        "mediaSessionId": device.lock().unwrap().media_session, "playerState": "PLAYING",
        "currentTime": 5990.0, "media": {"duration": duration}
    }]}))
    .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    push.send(json!({"type": "MEDIA_STATUS", "requestId": 0, "status": [{
        "mediaSessionId": device.lock().unwrap().media_session, "playerState": "IDLE",
        "idleReason": "FINISHED", "currentTime": duration
    }]}))
    .unwrap();
    let finished = wait_for(&client, &device_id, "finished").await;
    assert_eq!(finished["duration_secs"], duration);
    let item = client
        .ok(
            reqwest::Method::GET,
            &format!("/api/items/{movie_id}"),
            None,
        )
        .await;
    assert_eq!(item["watch"]["watched"], true, "{item}");

    // A device that fails on the original file gets an encoded stream,
    // which this server can't make without ffmpeg.
    device.lock().unwrap().refuse_loads = true;
    let (status, value) = client
        .call(
            reqwest::Method::POST,
            &format!("/api/cast/devices/{device_id}/play"),
            Some(json!({"item_id": movie_id})),
        )
        .await;
    assert_eq!(status, 503, "{value}");
    assert!(
        value["error"].as_str().unwrap().contains("ffmpeg"),
        "{value}"
    );
    let loads = device
        .lock()
        .unwrap()
        .received
        .iter()
        .filter(|(_, p)| p["type"] == "LOAD")
        .count();
    assert_eq!(loads, 3, "two casts, then one refused load");

    // Playback that fails on the device later ends the cast with a message.
    device.lock().unwrap().refuse_loads = false;
    client
        .ok(
            reqwest::Method::POST,
            &format!("/api/cast/devices/{device_id}/play"),
            Some(json!({"item_id": movie_id})),
        )
        .await;
    tokio::time::sleep(watchip_settle()).await;
    push.send(json!({"type": "MEDIA_STATUS", "requestId": 0, "status": [{
        "mediaSessionId": device.lock().unwrap().media_session, "playerState": "IDLE",
        "idleReason": "ERROR", "currentTime": 1.0
    }]}))
    .unwrap();
    let failed = wait_for(&client, &device_id, "failed").await;
    assert_eq!(failed["message"], "Living room couldn't play this video");
}

/// A little longer than the server waits before trusting the device's
/// status after loading.
fn watchip_settle() -> Duration {
    Duration::from_millis(3200)
}
