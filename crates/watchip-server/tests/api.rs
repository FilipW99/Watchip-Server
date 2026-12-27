//! End-to-end API test: setup, library scan with a fake TMDB, browsing,
//! progress and direct play. Runs without ffmpeg.

use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::extract::{Path as UrlPath, Query};
use axum::routing::get;
use serde_json::{Value, json};

use watchip_server::config::Config;

/// A stand-in for the TMDB API with one movie and one show.
fn fake_tmdb() -> Router {
    Router::new()
        .route("/configuration", get(|| async { Json(json!({})) }))
        .route(
            "/search/movie",
            get(|Query(q): Query<std::collections::HashMap<String, String>>| async move {
                assert_eq!(q.get("api_key").map(String::as_str), Some("test-key"));
                let results = if q.get("query").map(String::as_str) == Some("Heat") {
                    json!([
                        {"id": 999, "title": "Heat Wave", "release_date": "2019-01-01"},
                        {"id": 949, "title": "Heat", "release_date": "1995-12-15"}
                    ])
                } else {
                    json!([])
                };
                Json(json!({ "results": results }))
            }),
        )
        .route(
            "/movie/{id}",
            get(|UrlPath(id): UrlPath<i64>| async move {
                assert_eq!(id, 949);
                Json(json!({
                    "id": 949, "title": "Heat", "original_title": "Heat",
                    "overview": "A group of high-end professional thieves...",
                    "tagline": "A Los Angeles crime saga", "genres": [{"name": "Crime"}, {"name": "Drama"}],
                    "vote_average": 7.9, "runtime": 170, "release_date": "1995-12-15",
                    "poster_path": "/heat.jpg", "backdrop_path": "/heatbg.jpg", "imdb_id": "tt0113277"
                }))
            }),
        )
        .route(
            "/search/tv",
            get(|| async { Json(json!({ "results": [{"id": 95396, "name": "Severance", "first_air_date": "2022-02-17"}] })) }),
        )
        .route(
            "/tv/{id}",
            get(|| async {
                Json(json!({
                    "id": 95396, "name": "Severance", "overview": "Mark leads a team...",
                    "genres": [{"name": "Drama"}], "first_air_date": "2022-02-17",
                    "poster_path": "/sev.jpg", "episode_run_time": [55], "seasons": []
                }))
            }),
        )
        .route(
            "/tv/{id}/season/{season}",
            get(|| async {
                Json(json!({
                    "season_number": 1, "name": "Season 1", "poster_path": "/sev1.jpg",
                    "episodes": [
                        {"episode_number": 1, "name": "Good News About Hell", "runtime": 57},
                        {"episode_number": 2, "name": "Half Loop", "still_path": "/s1e2.jpg"}
                    ]
                }))
            }),
        )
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
        let value = response.json::<Value>().await.unwrap_or(Value::Null);
        (status, value)
    }

    async fn get(&self, path: &str) -> Value {
        let (status, value) = self.call(reqwest::Method::GET, path, None).await;
        assert_eq!(status, 200, "GET {path}: {value}");
        value
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        let (status, value) = self.call(reqwest::Method::POST, path, Some(body)).await;
        assert_eq!(status, 200, "POST {path}: {value}");
        value
    }
}

async fn wait_for_scan(client: &Client, library_id: i64) {
    for _ in 0..100 {
        let library = client.get(&format!("/api/libraries/{library_id}")).await;
        if library["task"].is_null() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("scan of library {library_id} didn't finish");
}

#[tokio::test]
async fn full_flow() {
    let tmdb = spawn(fake_tmdb()).await;
    let data = tempfile::tempdir().unwrap();
    let media = tempfile::tempdir().unwrap();
    let movies = media.path().join("Movies");
    let shows = media.path().join("Shows");
    write_file(&movies.join("Heat (1995)/Heat (1995).mp4"), 4096);
    write_file(&movies.join("Heat (1995)/Heat (1995)-trailer.mp4"), 10);
    write_file(
        &shows.join("Severance (2022)/Season 01/Severance - S01E01.mkv"),
        100,
    );
    write_file(
        &shows.join("Severance (2022)/Season 01/Severance - S01E02.mkv"),
        100,
    );
    // No episode number: skipped, and listed for admins.
    write_file(
        &shows.join("Severance (2022)/Season 01/Severance - Making Of.mkv"),
        100,
    );

    let mut config = Config::default();
    config.server.data_dir = Some(data.path().to_path_buf());
    config.metadata.tmdb_api_url = format!("http://{tmdb}");
    config.metadata.tmdb_api_key = Some("test-key".into());
    config.scanner.interval_minutes = 0;
    config.transcode.ffmpeg_path = Some("/nonexistent/ffmpeg".into());
    let state = watchip_server::build_state(config).await.unwrap();
    assert!(state.ffmpeg.is_none());
    let addr = spawn(watchip_server::app(state)).await;

    let mut client = Client {
        http: reqwest::Client::new(),
        base: format!("http://{addr}"),
        token: None,
    };

    // First run: setup is required and creates an admin.
    let info = client.get("/api/server").await;
    assert_eq!(info["setup_required"], true);
    // What apps check an address with (docs/connecting.md).
    assert_eq!(info["product"], "watchip");
    assert_eq!(info["api_version"], 1);
    assert_eq!(info["version"], watchip_server::VERSION);
    assert_eq!(info["id"].as_str().map(str::len), Some(36), "{info}");
    let (status, _) = client
        .call(reqwest::Method::GET, "/api/libraries", None)
        .await;
    assert_eq!(status, 401);
    let (status, _) = client
        .call(
            reqwest::Method::POST,
            "/api/auth/code",
            Some(json!({"device_name": "LG TV"})),
        )
        .await;
    assert_eq!(
        status, 409,
        "no codes before there's an account to sign in to"
    );
    let login = client
        .post(
            "/api/setup",
            json!({"username": "filip", "password": "secret123"}),
        )
        .await;
    assert_eq!(login["user"]["is_admin"], true);
    client.token = Some(login["token"].as_str().unwrap().to_string());
    let (status, _) = client
        .call(
            reqwest::Method::POST,
            "/api/setup",
            Some(json!({"username": "other", "password": "secret123"})),
        )
        .await;
    assert_eq!(status, 409, "setup only works once");

    // Signing a TV in with a code (docs/connecting.md): the TV asks for a
    // code without a token, someone signed in enters it, the TV's next poll
    // gets a token of its own.
    let tv = Client {
        http: reqwest::Client::new(),
        base: client.base.clone(),
        token: None,
    };
    let code = tv
        .post("/api/auth/code", json!({"device_name": "LG TV"}))
        .await;
    let secret = code["secret"].as_str().unwrap().to_string();
    let shown = code["code"].as_str().unwrap().to_string();
    assert_eq!(shown.len(), 6);
    assert_eq!(code["expires_in"], 600);
    assert_eq!(code["interval"], 2);
    let poll = json!({ "secret": secret });
    assert_eq!(
        tv.post("/api/auth/code/poll", poll.clone()).await["status"],
        "pending"
    );
    let (status, _) = tv
        .call(
            reqwest::Method::POST,
            "/api/auth/code/approve",
            Some(json!({ "code": shown })),
        )
        .await;
    assert_eq!(status, 401, "entering a code needs an account");
    let (status, wrong) = client
        .call(
            reqwest::Method::POST,
            "/api/auth/code/approve",
            Some(json!({"code": "ZZZZZZ"})),
        )
        .await;
    assert_eq!(status, 400, "{wrong}");
    let typed = format!("{} {}", &shown[..3], shown[3..].to_lowercase());
    let approved = client
        .post("/api/auth/code/approve", json!({ "code": typed }))
        .await;
    assert_eq!(approved["device_name"], "LG TV");
    let signed_in = tv.post("/api/auth/code/poll", poll.clone()).await;
    assert_eq!(signed_in["status"], "approved", "{signed_in}");
    assert_eq!(signed_in["user"]["username"], "filip");
    let tv = Client {
        token: Some(signed_in["token"].as_str().unwrap().to_string()),
        ..tv
    };
    assert_eq!(tv.get("/api/auth/me").await["username"], "filip");
    assert_ne!(tv.token, client.token);
    assert_eq!(
        tv.post("/api/auth/code/poll", poll).await["status"],
        "expired",
        "a code signs in once"
    );

    // Libraries are scanned and matched in the background.
    let movie_lib = client
        .post(
            "/api/libraries",
            json!({"name": "Movies", "kind": "movies", "paths": [movies.to_string_lossy()]}),
        )
        .await;
    let show_lib = client
        .post(
            "/api/libraries",
            json!({"name": "Shows", "kind": "shows", "paths": [shows.to_string_lossy()]}),
        )
        .await;
    let movie_lib_id = movie_lib["id"].as_i64().unwrap();
    let show_lib_id = show_lib["id"].as_i64().unwrap();
    wait_for_scan(&client, movie_lib_id).await;
    wait_for_scan(&client, show_lib_id).await;

    let page = client
        .get(&format!("/api/libraries/{movie_lib_id}/items"))
        .await;
    assert_eq!(page["total"], 1, "the trailer is ignored: {page}");
    let movie = &page["items"][0];
    assert_eq!(movie["title"], "Heat");
    assert_eq!(movie["tmdb_id"], 949, "the 1995 result is preferred");
    assert_eq!(movie["genres"], json!(["Crime", "Drama"]));
    assert_eq!(movie["metadata_status"], "matched");
    let movie_id = movie["id"].as_i64().unwrap();

    let page = client
        .get(&format!("/api/libraries/{show_lib_id}/items"))
        .await;
    let show = &page["items"][0];
    assert_eq!(show["title"], "Severance");
    assert_eq!(show["episodes"]["total"], 2);
    let show_id = show["id"].as_i64().unwrap();
    let library = client.get(&format!("/api/libraries/{show_lib_id}")).await;
    assert_eq!(library["skipped_files"], 1, "{library}");
    let skipped = client
        .get(&format!("/api/libraries/{show_lib_id}/skipped"))
        .await;
    assert_eq!(skipped.as_array().map(Vec::len), Some(1), "{skipped}");
    assert!(
        skipped[0]["path"]
            .as_str()
            .unwrap()
            .ends_with("Severance - Making Of.mkv"),
        "{skipped}"
    );
    assert_eq!(
        skipped[0]["reason"],
        "No season and episode number in the name, such as S01E02"
    );

    let detail = client.get(&format!("/api/items/{show_id}")).await;
    let season = &detail["children"][0];
    assert_eq!(season["title"], "Season 1");
    assert_eq!(detail["on_deck"]["title"], "Good News About Hell");
    let episodes = client
        .get(&format!("/api/items/{}/children", season["id"]))
        .await;
    assert_eq!(episodes[1]["title"], "Half Loop");
    assert_eq!(episodes[1]["show_title"], "Severance");
    assert_eq!(episodes[1]["still_path"], "/s1e2.jpg");
    let episode1 = episodes[0]["id"].as_i64().unwrap();
    let episode2 = episodes[1]["id"].as_i64().unwrap();

    // An episode names the one to play after it, for autoplay.
    let detail = client.get(&format!("/api/items/{episode1}")).await;
    assert_eq!(detail["next_episode"]["id"], episode2, "{detail}");
    assert_eq!(detail["next_episode"]["title"], "Half Loop");
    assert_eq!(detail["next_episode"]["show_title"], "Severance");
    let detail = client.get(&format!("/api/items/{episode2}")).await;
    assert!(detail["next_episode"].is_null(), "{detail}");

    // Autoplay is on until turned off; preferences change one at a time.
    let prefs = client.get("/api/auth/me/preferences").await;
    assert_eq!(prefs["autoplay_next"], true);
    let (status, _) = client
        .call(
            reqwest::Method::PUT,
            "/api/auth/me/preferences",
            Some(json!({"subtitle_language": "sv"})),
        )
        .await;
    assert_eq!(status, 200);
    let (status, prefs) = client
        .call(
            reqwest::Method::PUT,
            "/api/auth/me/preferences",
            Some(json!({"autoplay_next": false})),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(prefs["autoplay_next"], false);
    assert_eq!(prefs["subtitle_language"], "swe", "left as it was");
    let prefs = client.get("/api/auth/me/preferences").await;
    assert_eq!(prefs["autoplay_next"], false);

    // Progress feeds "continue watching" and the show's on-deck episode.
    client
        .post(
            &format!("/api/items/{episode1}/progress"),
            json!({"position_secs": 600.0, "duration_secs": 3000.0}),
        )
        .await;
    let home = client.get("/api/home").await;
    assert_eq!(home["continue_watching"][0]["id"], episode1);
    assert_eq!(
        home["continue_watching"][0]["watch"]["position_secs"],
        600.0
    );

    let watched = client
        .post(
            &format!("/api/items/{episode1}/progress"),
            json!({"position_secs": 2900.0, "duration_secs": 3000.0}),
        )
        .await;
    assert_eq!(watched["watched"], true);
    let home = client.get("/api/home").await;
    assert_eq!(
        home["continue_watching"][0]["id"], episode2,
        "next up: {home}"
    );
    let detail = client.get(&format!("/api/items/{show_id}")).await;
    assert_eq!(detail["on_deck"]["id"], episode2);

    // Search.
    let results = client.get("/api/search?q=hea").await;
    assert_eq!(results[0]["id"], movie_id);

    // Direct play with range requests.
    let play = client
        .post(
            &format!("/api/items/{movie_id}/play"),
            json!({"capabilities": {"containers": ["mp4"], "video_codecs": ["h264"], "audio_codecs": ["aac"]}}),
        )
        .await;
    assert_eq!(play["method"], "direct", "{play}");
    let url = format!("{}{}", client.base, play["url"].as_str().unwrap());
    let response = reqwest::Client::new()
        .get(&url)
        .header("Range", "bytes=0-99")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 206);
    assert_eq!(response.bytes().await.unwrap().len(), 100);

    // MKV needs a transcode, which needs ffmpeg.
    let (status, value) = client
        .call(
            reqwest::Method::POST,
            &format!("/api/items/{episode2}/play"),
            Some(json!({"capabilities": {"containers": ["mp4"]}})),
        )
        .await;
    assert_eq!(status, 503, "{value}");

    // Regular users can browse but not manage.
    client
        .post(
            "/api/users",
            json!({"username": "guest", "password": "guestpass"}),
        )
        .await;
    let mut guest = Client {
        http: reqwest::Client::new(),
        base: client.base.clone(),
        token: None,
    };
    let login = guest
        .post(
            "/api/auth/login",
            json!({"username": "guest", "password": "guestpass"}),
        )
        .await;
    guest.token = Some(login["token"].as_str().unwrap().to_string());
    assert_eq!(
        guest.get("/api/libraries").await.as_array().unwrap().len(),
        2
    );
    let (status, _) = guest
        .call(
            reqwest::Method::POST,
            "/api/libraries",
            Some(json!({"name": "x", "kind": "movies", "paths": ["/"]})),
        )
        .await;
    assert_eq!(status, 403);
    let (status, _) = guest
        .call(
            reqwest::Method::GET,
            &format!("/api/libraries/{show_lib_id}/skipped"),
            None,
        )
        .await;
    assert_eq!(status, 403, "only admins see file paths");
    let detail = guest.get(&format!("/api/items/{movie_id}")).await;
    assert_eq!(
        detail["files"][0]["path"], "",
        "paths are hidden from non-admins"
    );
    assert_eq!(detail["files"][0]["file_name"], "Heat (1995).mp4");

    // Removing a file removes its item on the next scan.
    // So does a skipped file from the list.
    std::fs::remove_file(shows.join("Severance (2022)/Season 01/Severance - S01E02.mkv")).unwrap();
    std::fs::remove_file(shows.join("Severance (2022)/Season 01/Severance - Making Of.mkv"))
        .unwrap();
    client
        .post(&format!("/api/libraries/{show_lib_id}/scan"), json!({}))
        .await;
    wait_for_scan(&client, show_lib_id).await;
    let page = client
        .get(&format!("/api/libraries/{show_lib_id}/items"))
        .await;
    assert_eq!(page["items"][0]["episodes"]["total"], 1);
    let library = client.get(&format!("/api/libraries/{show_lib_id}")).await;
    assert_eq!(library["skipped_files"], 0, "{library}");

    // Logging out invalidates the token.
    client.post("/api/auth/logout", json!({})).await;
    let (status, _) = client
        .call(reqwest::Method::GET, "/api/auth/me", None)
        .await;
    assert_eq!(status, 401);
}
