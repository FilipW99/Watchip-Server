//! Finding intros and end credits, against a real ffmpeg: a made-up show
//! whose episodes share an intro theme at different places, two of them
//! share their credits music, and the third has its own credits music but
//! credits in light text on black; plus an episode with named chapters.
//! Skipped when ffmpeg isn't installed.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};

use watchip_server::config::Config;

fn have_ffmpeg() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Seconds of each episode.
const LENGTH: f64 = 360.0;

/// A made-up tune: a note every quarter of a second, two partials, in an
/// order (`a` to `d`) that doesn't repeat for minutes.
fn tune(a: u32, b: u32, c: u32, d: u32) -> String {
    // Tunes start at different notes too.
    let n = format!("(floor(t*4)+{})", 37 * a + 101 * b + 13 * c + 7 * d);
    format!(
        "0.25*sin(2*PI*t*(300+1.4*mod({n}*{n}*{a}+{n}*{b}\\,1009)))\
         +0.2*sin(2*PI*t*(450+1.2*mod({n}*{n}*{c}+{n}*{d}\\,997)))"
    )
}

/// The numbers that make a tune (see `tune`).
type Tune = (u32, u32, u32, u32);

const THEME: Tune = (7, 3, 5, 11);
const CREDITS: Tune = (3, 1, 11, 2);

/// Pieces of audio, each a tune for some seconds.
fn audio(pieces: &[(Tune, f64)]) -> (Vec<String>, String) {
    let inputs = pieces
        .iter()
        .map(|((a, b, c, d), secs)| {
            format!("aevalsrc=exprs='{}':s=44100:d={secs}", tune(*a, *b, *c, *d))
        })
        .collect();
    let labels: String = (0..pieces.len()).map(|i| format!("[{i}:a]")).collect();
    let graph = format!("{labels}concat=n={}:v=0:a=1[audio]", pieces.len());
    (inputs, graph)
}

/// An episode: `pieces` of audio, colourful video, and the last
/// `credits_picture` seconds in scrolling light dashes on black, followed
/// by `after` seconds of colour (logos).
fn make_episode(path: &Path, pieces: &[(Tune, f64)], credits_picture: f64, after: f64) {
    let (inputs, audio_graph) = audio(pieces);
    let mut command = Command::new("ffmpeg");
    command.args(["-hide_banner", "-loglevel", "error", "-y"]);
    for input in &inputs {
        command.args(["-f", "lavfi", "-i", input]);
    }
    let main = LENGTH - credits_picture - after;
    command.args([
        "-f",
        "lavfi",
        "-i",
        &format!("testsrc2=size=320x180:rate=10:d={main}"),
    ]);
    let mut graph = vec![audio_graph];
    if credits_picture > 0.0 {
        command.args([
            "-f",
            "lavfi",
            "-i",
            &format!("color=c=black:size=320x180:rate=10:d={credits_picture}"),
        ]);
        command.args([
            "-f",
            "lavfi",
            "-i",
            &format!("smptebars=size=320x180:rate=10:d={after}"),
        ]);
        let v = inputs.len();
        graph.push(format!(
            "[{}:v]format=gray,geq=lum='if(lt(mod(Y+T*15\\,24)\\,4)*lt(mod(X\\,5)\\,2)\
             *between(X\\,60\\,260)*between(Y\\,20\\,160)\\,235\\,16)',format=yuv420p[credits];\
             [{v}:v][credits][{}:v]concat=n=3:v=1:a=0[video]",
            v + 1,
            v + 2
        ));
    } else {
        graph.push(format!("[{}:v]null[video]", inputs.len()));
    }
    command
        .args(["-filter_complex", &graph.join(";")])
        .args(["-map", "[video]", "-map", "[audio]"])
        // Keyframes every 5 seconds only, so the picture's credits have to
        // be narrowed down between them.
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "50",
            "-sc_threshold",
            "0",
        ])
        .args(["-c:a", "aac", "-b:a", "96k"])
        .arg(path);
    assert!(command.status().unwrap().success(), "making {path:?}");
}

/// An episode with chapters named "Opening" and "Ending".
fn make_chaptered(path: &Path, work: &Path) {
    let metadata = work.join("chapters.txt");
    let chapter = |start: u32, end: u32, title: &str| {
        format!("[CHAPTER]\nTIMEBASE=1/1000\nSTART={start}000\nEND={end}000\ntitle={title}\n")
    };
    std::fs::write(
        &metadata,
        format!(
            ";FFMETADATA1\n{}{}{}{}{}",
            chapter(0, 60, "Prologue"),
            chapter(60, 90, "Opening"),
            chapter(90, 300, "Part A"),
            chapter(300, 340, "Ending"),
            chapter(340, 360, "Preview"),
        ),
    )
    .unwrap();
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args([
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc2=size=320x180:rate=10:d={LENGTH}"),
        ])
        .args(["-f", "lavfi", "-i", &format!("sine=f=440:d={LENGTH}")])
        .arg("-i")
        .arg(&metadata)
        .args(["-map", "0:v", "-map", "1:a", "-map_chapters", "2"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac"])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

struct Server {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl Server {
    async fn send(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Value {
        let mut request = self
            .http
            .request(method.clone(), format!("{}{path}", self.base))
            .bearer_auth(&self.token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        let value: Value = response.json().await.unwrap_or(Value::Null);
        assert!(status.is_success(), "{method} {path}: {status} {value}");
        value
    }

    async fn get(&self, path: &str) -> Value {
        self.send(reqwest::Method::GET, path, None).await
    }

    async fn markers(&self, item_id: i64) -> Vec<Value> {
        let body = json!({"capabilities": {
            "containers": ["mkv"], "video_codecs": ["h264"], "audio_codecs": ["aac"]
        }});
        let play = self
            .send(
                reqwest::Method::POST,
                &format!("/api/items/{item_id}/play"),
                Some(body),
            )
            .await;
        play["markers"].as_array().unwrap().clone()
    }

    /// The episodes of each show, by show title.
    async fn episodes(&self, library_id: i64) -> Vec<(String, Vec<i64>)> {
        let shows = self
            .get(&format!("/api/libraries/{library_id}/items"))
            .await;
        let mut found = Vec::new();
        for show in shows["items"].as_array().unwrap() {
            let detail = self.get(&format!("/api/items/{}", show["id"])).await;
            let mut episodes = Vec::new();
            for season in detail["children"].as_array().unwrap() {
                let season = self.get(&format!("/api/items/{}", season["id"])).await;
                for episode in season["children"].as_array().unwrap() {
                    episodes.push(episode["id"].as_i64().unwrap());
                }
            }
            found.push((show["title"].as_str().unwrap().to_string(), episodes));
        }
        found.sort();
        found
    }
}

fn marker<'a>(markers: &'a [Value], kind: &str) -> Option<&'a Value> {
    markers.iter().find(|m| m["kind"] == kind)
}

fn assert_near(marker: &Value, field: &str, expected: f64, tolerance: f64) {
    let value = marker[field].as_f64().unwrap();
    assert!(
        (value - expected).abs() <= tolerance,
        "{field} is {value}, expected {expected}: {marker}"
    );
}

#[tokio::test]
async fn finds_intros_and_credits() {
    if !have_ffmpeg() {
        eprintln!("ffmpeg not installed; skipping");
        return;
    }
    let data = tempfile::tempdir().unwrap();
    let media = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let season = media.path().join("Made Up").join("Season 01");
    std::fs::create_dir_all(&season).unwrap();
    // The theme 10, 25 and 5 seconds in; shared credits music for the last
    // 40 seconds of the first two; the third's credits only in the picture.
    make_episode(
        &season.join("Made Up - S01E01.mkv"),
        &[
            ((5, 7, 3, 13), 10.0),
            (THEME, 30.0),
            ((5, 8, 3, 14), 280.0),
            (CREDITS, 40.0),
        ],
        0.0,
        0.0,
    );
    make_episode(
        &season.join("Made Up - S01E02.mkv"),
        &[
            ((9, 2, 7, 4), 25.0),
            (THEME, 30.0),
            ((9, 3, 7, 5), 265.0),
            (CREDITS, 40.0),
        ],
        0.0,
        0.0,
    );
    make_episode(
        &season.join("Made Up - S01E03.mkv"),
        &[
            ((11, 5, 13, 8), 5.0),
            (THEME, 30.0),
            ((11, 6, 13, 9), 275.0),
            ((13, 9, 2, 6), 50.0),
        ],
        33.0,
        17.0,
    );
    let chaptered = media.path().join("Chaptered").join("Season 01");
    std::fs::create_dir_all(&chaptered).unwrap();
    make_chaptered(&chaptered.join("Chaptered - S01E01.mkv"), work.path());

    let mut config = Config::default();
    config.server.data_dir = Some(data.path().to_path_buf());
    config.scanner.interval_minutes = 0;
    let state = watchip_server::build_state(config).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn({
        let state = state.clone();
        async move {
            axum::serve(listener, watchip_server::app(state))
                .await
                .unwrap()
        }
    });
    let http = reqwest::Client::new();
    let base = format!("http://{addr}");
    let login: Value = http
        .post(format!("{base}/api/setup"))
        .json(&json!({"username": "admin", "password": "secret123"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let server = Server {
        http,
        base,
        token: login["token"].as_str().unwrap().to_string(),
    };
    let library = server
        .send(
            reqwest::Method::POST,
            "/api/libraries",
            Some(json!({"name": "Shows", "kind": "shows", "paths": [media.path().to_string_lossy()]})),
        )
        .await;
    let library_id = library["id"].as_i64().unwrap();
    for _ in 0..200 {
        let lib = server.get(&format!("/api/libraries/{library_id}")).await;
        if lib["task"].is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let shows = server.episodes(library_id).await;
    assert_eq!(shows.len(), 2, "{shows:?}");
    let (chaptered, made_up) = (&shows[0].1, &shows[1].1);
    assert_eq!(made_up.len(), 3);

    // Nothing is known before the episodes are looked at.
    assert!(server.markers(made_up[0]).await.is_empty());
    assert!(
        watchip_server::markers::look_at_new(&state, || false)
            .await
            .unwrap()
    );

    let first = server.markers(made_up[0]).await;
    let intro = marker(&first, "intro").expect("intro of episode 1");
    assert_near(intro, "start_secs", 10.0, 1.0);
    assert_near(intro, "end_secs", 40.0, 1.0);
    assert_eq!(intro["source"], "audio");
    let credits = marker(&first, "credits").expect("credits of episode 1");
    assert_near(credits, "start_secs", 320.0, 1.0);
    assert_near(credits, "end_secs", 360.0, 1.0);
    assert_eq!(credits["at_end"], true);
    assert_eq!(credits["source"], "audio");

    let second = server.markers(made_up[1]).await;
    assert_near(marker(&second, "intro").unwrap(), "start_secs", 25.0, 1.0);
    assert_near(
        marker(&second, "credits").unwrap(),
        "start_secs",
        320.0,
        1.0,
    );

    let third = server.markers(made_up[2]).await;
    assert_near(marker(&third, "intro").unwrap(), "start_secs", 5.0, 1.0);
    let credits = marker(&third, "credits").expect("credits of episode 3 from the picture");
    assert_eq!(credits["source"], "video");
    assert_near(credits, "start_secs", 310.0, 0.5);
    assert_near(credits, "end_secs", 343.0, 0.5);
    assert_eq!(credits["at_end"], true);

    let chapters = server.markers(chaptered[0]).await;
    let intro = marker(&chapters, "intro").unwrap();
    assert_eq!(intro["source"], "chapters");
    assert_near(intro, "start_secs", 60.0, 0.1);
    assert_near(intro, "end_secs", 90.0, 0.1);
    let credits = marker(&chapters, "credits").unwrap();
    assert_near(credits, "start_secs", 300.0, 0.1);
    assert_eq!(credits["at_end"], true);

    // Stopping once the credits have started counts as watched, though
    // it's before the last tenth of the episode.
    let progress = server
        .send(
            reqwest::Method::POST,
            &format!("/api/items/{}/progress", made_up[0]),
            Some(json!({"position_secs": 321.0, "duration_secs": LENGTH})),
        )
        .await;
    assert_eq!(progress["watched"], true, "{progress}");
    let progress = server
        .send(
            reqwest::Method::POST,
            &format!("/api/items/{}/progress", made_up[1]),
            Some(json!({"position_secs": 300.0, "duration_secs": LENGTH})),
        )
        .await;
    assert_eq!(progress["watched"], false, "{progress}");

    // Nothing changed, so a second look has nothing to do.
    let started = std::time::Instant::now();
    watchip_server::markers::look_at_new(&state, || false)
        .await
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
}

/// A sitcom's theme of 11 seconds, and a channel's logo music of 5.
const SHORT_THEME: Tune = (13, 2, 9, 5);
const LOGO: Tune = (2, 13, 5, 9);

#[tokio::test]
async fn finds_short_intros_but_not_logos() {
    if !have_ffmpeg() {
        eprintln!("ffmpeg not installed; skipping");
        return;
    }
    let data = tempfile::tempdir().unwrap();
    let media = tempfile::tempdir().unwrap();
    // The theme after cold opens of different lengths; the logo music at
    // the start of every episode of another show.
    let sitcom = media.path().join("Sitcom").join("Season 03");
    let logos = media.path().join("Logos").join("Season 01");
    for dir in [&sitcom, &logos] {
        std::fs::create_dir_all(dir).unwrap();
    }
    for (episode, cold_open) in [(1u32, 30.0), (2, 52.0), (3, 18.0)] {
        let own = |n: u32| (episode + 20, n, episode + 3, n + 1);
        make_episode(
            &sitcom.join(format!("Sitcom - S03E0{episode}.mkv")),
            &[
                (own(1), cold_open),
                (SHORT_THEME, 11.0),
                (own(2), LENGTH - cold_open - 11.0),
            ],
            0.0,
            0.0,
        );
        let own = |n: u32| (episode + 40, n + 5, episode + 7, n + 2);
        make_episode(
            &logos.join(format!("Logos - S01E0{episode}.mkv")),
            &[(LOGO, 5.0), (own(1), LENGTH - 5.0)],
            0.0,
            0.0,
        );
    }

    let mut config = Config::default();
    config.server.data_dir = Some(data.path().to_path_buf());
    config.scanner.interval_minutes = 0;
    let state = watchip_server::build_state(config).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn({
        let state = state.clone();
        async move {
            axum::serve(listener, watchip_server::app(state))
                .await
                .unwrap()
        }
    });
    let http = reqwest::Client::new();
    let base = format!("http://{addr}");
    let login: Value = http
        .post(format!("{base}/api/setup"))
        .json(&json!({"username": "admin", "password": "secret123"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let server = Server {
        http,
        base,
        token: login["token"].as_str().unwrap().to_string(),
    };
    let library = server
        .send(
            reqwest::Method::POST,
            "/api/libraries",
            Some(json!({"name": "Shows", "kind": "shows", "paths": [media.path().to_string_lossy()]})),
        )
        .await;
    let library_id = library["id"].as_i64().unwrap();
    for _ in 0..200 {
        let lib = server.get(&format!("/api/libraries/{library_id}")).await;
        if lib["task"].is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let shows = server.episodes(library_id).await;
    assert_eq!(shows.len(), 2, "{shows:?}");
    let (logos, sitcom) = (&shows[0].1, &shows[1].1);
    watchip_server::markers::look_at_new(&state, || false)
        .await
        .unwrap();

    for (id, cold_open) in sitcom.iter().zip([30.0, 52.0, 18.0]) {
        let markers = server.markers(*id).await;
        let intro = marker(&markers, "intro").unwrap_or_else(|| panic!("{markers:?}"));
        assert_near(intro, "start_secs", cold_open, 1.0);
        assert_near(intro, "end_secs", cold_open + 11.0, 1.0);
    }
    for id in logos {
        let markers = server.markers(*id).await;
        assert!(marker(&markers, "intro").is_none(), "{markers:?}");
    }
}
