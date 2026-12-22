//! Online subtitles against stand-ins for OpenSubtitles.com and SubDL:
//! settings, searching, downloading, saving, quotas and automatic
//! downloads. Runs without ffmpeg.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, body::Bytes};
use serde_json::{Value, json};

use watchip_server::config::Config;

const API_KEY: &str = "app-key";

#[derive(Clone, Default)]
struct Fake {
    addr: Arc<std::sync::OnceLock<SocketAddr>>,
    searches: Arc<AtomicUsize>,
}

fn check_headers(headers: &HeaderMap) {
    assert_eq!(headers["api-key"], API_KEY);
    let agent = headers["user-agent"].to_str().unwrap();
    assert!(agent.starts_with("Watchip v"), "{agent}");
}

/// A stand-in for both sites, on one address.
fn fake_sites(fake: Fake) -> Router {
    Router::new()
        .route(
            "/os/login",
            post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                check_headers(&headers);
                if body["password"] != "right" {
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({"message": "Invalid"})),
                    );
                }
                (
                    StatusCode::OK,
                    Json(json!({
                        "user": {"allowed_downloads": 20, "vip": false},
                        "base_url": "api.opensubtitles.com",
                        "token": "jwt-token",
                        "status": 200
                    })),
                )
            }),
        )
        .route(
            "/os/subtitles",
            get(
                |State(fake): State<Fake>,
                 headers: HeaderMap,
                 Query(q): Query<std::collections::HashMap<String, String>>| async move {
                    check_headers(&headers);
                    fake.searches.fetch_add(1, Ordering::SeqCst);
                    assert_eq!(q["type"], "movie");
                    assert_eq!(q["query"], "harbour lights");
                    assert_eq!(q["year"], "2021");
                    assert_eq!(q["moviehash"].len(), 16);
                    let result = |file_id: i64, language: &str, release: &str, hash: bool| {
                        json!({"id": "1", "type": "subtitle", "attributes": {
                            "language": language, "release": release, "download_count": 500,
                            "hearing_impaired": false, "foreign_parts_only": false,
                            "machine_translated": false, "moviehash_match": hash,
                            "files": [{"file_id": file_id, "cd_number": 1, "file_name": "x.srt"}]
                        }})
                    };
                    let data = match q["languages"].as_str() {
                        "sv" => vec![
                            result(11, "sv", "Harbour.Lights.2021.720p.WEB", false),
                            result(12, "sv", "Harbour.Lights.2021.1080p.BluRay-GRP", true),
                            result(666, "sv", "Over.Quota", false),
                        ],
                        "en" => vec![result(21, "en", "Harbour.Lights.2021", false)],
                        _ => vec![],
                    };
                    Json(json!({"total_count": data.len(), "data": data}))
                },
            ),
        )
        .route(
            "/os/download",
            post(
                |State(fake): State<Fake>, headers: HeaderMap, Json(body): Json<Value>| async move {
                    check_headers(&headers);
                    assert_eq!(headers["authorization"], "Bearer jwt-token");
                    let file_id = body["file_id"].as_i64().unwrap();
                    if file_id == 666 {
                        return (
                            StatusCode::NOT_ACCEPTABLE,
                            Json(json!({
                                "requests": 21, "remaining": 0,
                                "message": "You have downloaded your allowed 20 subtitles",
                                "reset_time_utc": "2000-01-01T00:00:00.000Z"
                            })),
                        );
                    }
                    let addr = fake.addr.get().unwrap();
                    (
                        StatusCode::OK,
                        Json(json!({
                            "link": format!("http://{addr}/files/{file_id}.srt"),
                            "file_name": "x.srt", "requests": 1, "remaining": 19,
                            "message": "", "reset_time": "", "reset_time_utc": ""
                        })),
                    )
                },
            ),
        )
        .route(
            "/files/{name}",
            get(|UrlPath(name): UrlPath<String>| async move {
                format!("1\n00:00:01,000 --> 00:00:02,000\nFrom OpenSubtitles {name}, på svenska\n")
            }),
        )
        .route(
            "/subdl/subtitles",
            get(
                |Query(q): Query<std::collections::HashMap<String, String>>| async move {
                    assert_eq!(q["api_key"], "subdl-key");
                    assert_eq!(q["type"], "movie");
                    assert_eq!(q["film_name"], "Harbour Lights");
                    let subtitles = match q["languages"].as_str() {
                        "SV" => json!([{
                            "release_name": "Harbour.Lights.2021.1080p.BluRay-GRP",
                            "name": "SUBDL::harbour.zip", "url": "/subtitle/1-2.zip?api_key=subdl-key",
                            "language": "SV", "hi": false, "full_season": false
                        }]),
                        _ => json!([]),
                    };
                    Json(json!({"status": true, "results": [], "subtitles": subtitles}))
                },
            ),
        )
        .route(
            "/dl/subtitle/{name}",
            get(|UrlPath(name): UrlPath<String>, headers: HeaderMap| async move {
                assert_eq!(name, "1-2.zip");
                assert_eq!(headers["x-api-key"], "subdl-key");
                // Windows-1252, as on many subtitle sites.
                let srt = b"1\r\n00:00:01,000 --> 00:00:02,000\r\nFr\xE5n SubDL, \xE4ntligen\r\n"
                    .to_vec();
                Bytes::from(zip(&[
                    ("readme.txt", b"hi"),
                    ("Harbour.Lights.sv.srt", &srt),
                ]))
                .into_response()
            }),
        )
        .with_state(fake)
}

/// A ZIP archive with stored (uncompressed) entries.
fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, content) in files {
        let offset = out.len() as u32;
        let header = |out: &mut Vec<u8>, central_record: bool| {
            if central_record {
                out.extend(0x0201_4b50u32.to_le_bytes());
                out.extend([20, 0]);
            } else {
                out.extend(0x0403_4b50u32.to_le_bytes());
            }
            out.extend([20, 0, 0, 0, 0, 0]);
            out.extend([0; 8]);
            out.extend((content.len() as u32).to_le_bytes());
            out.extend((content.len() as u32).to_le_bytes());
            out.extend((name.len() as u16).to_le_bytes());
            out.extend(0u16.to_le_bytes());
            if central_record {
                out.extend([0; 10]);
                out.extend(offset.to_le_bytes());
            }
            out.extend(name.as_bytes());
        };
        header(&mut out, false);
        out.extend(*content);
        header(&mut central, true);
    }
    let central_offset = out.len() as u32;
    out.extend(&central);
    out.extend(0x0605_4b50u32.to_le_bytes());
    out.extend([0; 4]);
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((central.len() as u32).to_le_bytes());
    out.extend(central_offset.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}

async fn spawn(app: Router) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    addr
}

struct Client {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl Client {
    async fn call(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(&self.token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    async fn ok(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Value {
        let (status, value) = self.call(method.clone(), path, body).await;
        assert_eq!(status, 200, "{method} {path}: {value}");
        value
    }
}

#[tokio::test]
async fn searches_downloads_and_fetches_automatically() {
    let fake = Fake::default();
    let sites = spawn(fake_sites(fake.clone())).await;
    fake.addr.set(sites).unwrap();

    let data = tempfile::tempdir().unwrap();
    let media = tempfile::tempdir().unwrap();
    let movie_dir = media.path().join("Harbour Lights (2021)");
    std::fs::create_dir_all(&movie_dir).unwrap();
    let video = movie_dir.join("Harbour Lights (2021).mkv");
    std::fs::write(&video, (0..300_000u32).map(|i| i as u8).collect::<Vec<_>>()).unwrap();

    let mut config = Config::default();
    config.server.data_dir = Some(data.path().to_path_buf());
    config.scanner.interval_minutes = 0;
    config.transcode.ffmpeg_path = Some("/nonexistent/ffmpeg".into());
    config.subtitles.opensubtitles_api_key = Some(API_KEY.into());
    config.subtitles.opensubtitles_api_url = format!("http://{sites}/os");
    config.subtitles.subdl_api_url = format!("http://{sites}/subdl");
    config.subtitles.subdl_download_url = format!("http://{sites}/dl");
    // As if built in; a key entered under Settings would win.
    config.subtitles.subdl_api_key = Some("subdl-key".into());
    config.subtitles.search_interval_hours = 0;
    let state = watchip_server::build_state(config).await.unwrap();
    let addr = spawn(watchip_server::app(state)).await;

    let http = reqwest::Client::new();
    let login: Value = http
        .post(format!("http://{addr}/api/setup"))
        .json(&json!({"username": "admin", "password": "secret123"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let client = Client {
        http,
        base: format!("http://{addr}"),
        token: login["token"].as_str().unwrap().to_string(),
    };
    let library = client
        .ok(
            reqwest::Method::POST,
            "/api/libraries",
            Some(json!({"name": "Movies", "kind": "movies", "paths": [media.path().to_string_lossy()]})),
        )
        .await;
    let library_id = library["id"].as_i64().unwrap();
    let mut item_id = None;
    for _ in 0..100 {
        let lib = client
            .ok(
                reqwest::Method::GET,
                &format!("/api/libraries/{library_id}"),
                None,
            )
            .await;
        if lib["task"].is_null() {
            let items = client
                .ok(
                    reqwest::Method::GET,
                    &format!("/api/libraries/{library_id}/items"),
                    None,
                )
                .await;
            item_id = items["items"][0]["id"].as_i64();
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let item_id = item_id.expect("movie was scanned");

    // Nothing set up but the built-in OpenSubtitles key: anonymous searches
    // work.
    let settings = client.ok(reqwest::Method::GET, "/api/settings", None).await;
    assert_eq!(settings["subtitles"]["opensubtitles_available"], true);
    assert_eq!(settings["subtitles"]["subdl_builtin"], true);
    assert_eq!(settings["subtitles"]["subdl_api_key_set"], false);

    // A wrong password is refused and not stored.
    let (status, error) = client
        .call(
            reqwest::Method::PUT,
            "/api/settings",
            Some(json!({"opensubtitles_username": "filip", "opensubtitles_password": "wrong"})),
        )
        .await;
    assert_eq!(status, 400, "{error}");
    assert!(error["error"].as_str().unwrap().contains("rejected"));
    let settings = client
        .ok(
            reqwest::Method::PUT,
            "/api/settings",
            Some(json!({
                "opensubtitles_username": "filip", "opensubtitles_password": "right",
                "subdl_api_key": "subdl-key"
            })),
        )
        .await;
    let subtitles = &settings["subtitles"];
    assert_eq!(subtitles["opensubtitles_username"], "filip");
    assert_eq!(
        subtitles["opensubtitles_status"],
        "Signed in, 20 downloads a day"
    );
    assert_eq!(subtitles["subdl_api_key_set"], true);
    assert!(subtitles.get("opensubtitles_password").is_none());

    // Searching both sites: the result made for this file comes first.
    let search = client
        .ok(
            reqwest::Method::GET,
            &format!("/api/items/{item_id}/subtitles/online?language=sv"),
            None,
        )
        .await;
    assert_eq!(search["language"], "swe");
    assert_eq!(search["providers"].as_array().unwrap().len(), 2);
    let results = search["results"].as_array().unwrap();
    assert_eq!(results.len(), 4, "{search}");
    assert!(
        !search.to_string().contains("subdl-key"),
        "the SubDL key never reaches clients: {search}"
    );
    assert_eq!(results[0]["id"], "12");
    assert_eq!(results[0]["hash_match"], true);
    let subdl = results.iter().find(|r| r["provider"] == "subdl").unwrap();
    assert_eq!(subdl["language"], "swe");

    // Downloading saves the file next to the video.
    let saved = movie_dir.join("Harbour Lights (2021).sv.srt");
    client
        .ok(
            reqwest::Method::POST,
            &format!("/api/items/{item_id}/subtitles/online"),
            Some(json!({"candidate": results[0]})),
        )
        .await;
    let text = std::fs::read_to_string(&saved).unwrap();
    assert!(
        text.contains("From OpenSubtitles 12.srt, på svenska"),
        "{text}"
    );

    // Picking another one replaces Watchip's earlier download; the archive
    // is unpacked and converted to UTF-8.
    client
        .ok(
            reqwest::Method::POST,
            &format!("/api/items/{item_id}/subtitles/online"),
            Some(json!({"candidate": subdl})),
        )
        .await;
    let text = std::fs::read_to_string(&saved).unwrap();
    assert!(text.contains("Från SubDL, äntligen"), "{text}");

    std::fs::remove_file(&saved).unwrap();

    // A file Watchip didn't write is never overwritten.
    let own = movie_dir.join("Harbour Lights (2021).en.srt");
    std::fs::write(&own, "mine").unwrap();
    client
        .ok(
            reqwest::Method::POST,
            &format!("/api/items/{item_id}/subtitles/online"),
            Some(json!({"candidate": {"provider": "opensubtitles", "id": "21", "language": "en"}})),
        )
        .await;
    assert_eq!(std::fs::read_to_string(&own).unwrap(), "mine");
    let second = std::fs::read_to_string(movie_dir.join("Harbour Lights (2021).en.2.srt")).unwrap();
    assert!(second.contains("From OpenSubtitles 21.srt"), "{second}");

    // The daily limit comes back as a clear error.
    let quota = results.iter().find(|r| r["id"] == "666").unwrap();
    let (status, error) = client
        .call(
            reqwest::Method::POST,
            &format!("/api/items/{item_id}/subtitles/online"),
            Some(json!({"candidate": quota})),
        )
        .await;
    assert_eq!(status, 503, "{error}");
    assert!(
        error["error"].as_str().unwrap().contains("download limit"),
        "{error}"
    );

    // Automatic downloads: Swedish is missing, English is there, so only
    // Swedish is searched for and fetched.
    let searches_before = fake.searches.load(Ordering::SeqCst);
    client
        .ok(
            reqwest::Method::PUT,
            "/api/settings",
            Some(json!({"auto_subtitle_languages": ["sv", "en"]})),
        )
        .await;
    let mut found = false;
    for _ in 0..100 {
        if saved.is_file() {
            found = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(found, "Swedish subtitles were downloaded automatically");
    let text = std::fs::read_to_string(&saved).unwrap();
    assert!(text.contains("From OpenSubtitles 12.srt"), "{text}");
    assert_eq!(std::fs::read_to_string(&own).unwrap(), "mine");
    assert_eq!(
        fake.searches.load(Ordering::SeqCst),
        searches_before + 1,
        "English wasn't searched for"
    );

    // Read-only media folders: downloads go to Watchip's data folder and
    // still show up.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::remove_file(&saved).unwrap();
        std::fs::set_permissions(&movie_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let writable = std::fs::write(movie_dir.join("probe"), "x").is_ok();
        if !writable {
            client
                .ok(
                    reqwest::Method::POST,
                    &format!("/api/items/{item_id}/subtitles/online"),
                    Some(json!({"candidate": results[0]})),
                )
                .await;
            let kept: Vec<_> = walk(&data.path().join("subtitles"));
            assert_eq!(kept.len(), 1, "{kept:?}");
            assert!(kept[0].ends_with("Harbour Lights (2021).sv.srt"));
        }
        std::fs::set_permissions(&movie_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[cfg(unix)]
fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(walk(&path));
        } else {
            files.push(path);
        }
    }
    files
}
