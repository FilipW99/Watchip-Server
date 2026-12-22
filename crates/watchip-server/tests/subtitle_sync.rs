//! Syncing subtitles to the speech in a video, against a real ffmpeg: the
//! speech is synthesized with ffmpeg's flite filter. Skipped when ffmpeg or
//! its flite filter isn't installed (Ubuntu's ffmpeg has it).

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};

use watchip_server::config::Config;

fn have_flite() -> bool {
    Command::new("ffmpeg")
        .args(["-hide_banner", "-filters"])
        .output()
        .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains("flite"))
}

/// Seconds of the test video.
const LENGTH: f64 = 240.0;

/// Lines of made-up dialogue: (start, end, text), with pauses between.
fn script() -> Vec<(f64, f64, String)> {
    const WORDS: [&str; 24] = [
        "where",
        "are",
        "you",
        "going",
        "tonight",
        "I",
        "told",
        "you",
        "not",
        "to",
        "call",
        "me",
        "again",
        "we",
        "need",
        "to",
        "talk",
        "about",
        "what",
        "happened",
        "at",
        "the",
        "office",
        "yesterday",
    ];
    let mut state = 7u64;
    let mut next = || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) as usize
    };
    let mut lines = Vec::new();
    let mut t = 3.0;
    while t < LENGTH - 10.0 {
        let count = 3 + next() % 6;
        let text: Vec<&str> = (0..count).map(|_| WORDS[next() % WORDS.len()]).collect();
        // flite's voice says about three words a second.
        let end = t + count as f64 * 0.33;
        lines.push((t, end, text.join(" ")));
        t = end + 0.5 + (next() % 50) as f64 / 10.0;
    }
    lines
}

fn srt(lines: &[(f64, f64, String)], shift: f64) -> String {
    let time = |t: f64| {
        let ms = ((t + shift) * 1000.0).round() as u64;
        format!(
            "{:02}:{:02}:{:02},{:03}",
            ms / 3_600_000,
            ms / 60_000 % 60,
            ms / 1000 % 60,
            ms % 1000
        )
    };
    lines
        .iter()
        .enumerate()
        .map(|(i, (start, end, text))| {
            format!("{}\n{} --> {}\n{text}\n\n", i + 1, time(*start), time(*end))
        })
        .collect()
}

/// A video whose sound is the script spoken over some noise, with the
/// script as an embedded English track.
fn make_video(path: &Path, lines: &[(f64, f64, String)], work: &Path) {
    let embedded = work.join("embedded.srt");
    std::fs::write(&embedded, srt(lines, 0.0)).unwrap();
    let mut command = Command::new("ffmpeg");
    command.args(["-hide_banner", "-loglevel", "error", "-y"]);
    let mut graph = Vec::new();
    for (i, (start, _, text)) in lines.iter().enumerate() {
        command.args([
            "-f",
            "lavfi",
            "-i",
            &format!("flite=text='{text}':voice=slt"),
        ]);
        let ms = (start * 1000.0).round() as u64;
        graph.push(format!("[{i}:a]aresample=48000,adelay={ms}[s{i}]"));
    }
    let noise = lines.len();
    command.args([
        "-f",
        "lavfi",
        "-i",
        &format!("anoisesrc=color=pink:amplitude=0.03:r=48000:d={LENGTH}"),
    ]);
    let video = noise + 1;
    command.args([
        "-f",
        "lavfi",
        "-i",
        &format!("color=c=black:size=320x180:rate=10:d={LENGTH}"),
    ]);
    command.arg("-i").arg(&embedded);
    let inputs: String = (0..lines.len()).map(|i| format!("[s{i}]")).collect();
    graph.push(format!(
        "{inputs}[{noise}:a]amix=inputs={}:normalize=0:duration=longest,atrim=0:{LENGTH}[audio]",
        lines.len() + 1
    ));
    command
        .args(["-filter_complex", &graph.join(";")])
        .args(["-map", &format!("{video}:v"), "-map", "[audio]"])
        .args(["-map", &format!("{}:0", video + 1)])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac"])
        .args(["-c:s", "srt", "-metadata:s:s:0", "language=eng"])
        .arg(path);
    let status = command.status().unwrap();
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

    async fn play(&self, item_id: i64) -> Value {
        let body = json!({"capabilities": {
            "containers": ["mkv"], "video_codecs": ["h264"], "audio_codecs": ["aac"]
        }});
        self.send(
            reqwest::Method::POST,
            &format!("/api/items/{item_id}/play"),
            Some(body),
        )
        .await
    }

    async fn sync(&self, item_id: i64, play: &Value, track: &str, automatic: bool) -> Value {
        self.send(
            reqwest::Method::POST,
            &format!("/api/items/{item_id}/subtitles/sync"),
            Some(json!({
                "session_id": play["session_id"], "track": track, "automatic": automatic
            })),
        )
        .await
    }
}

fn track(play: &Value, external: bool) -> &Value {
    play["subtitles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["external"] == external)
        .unwrap_or_else(|| panic!("no track in {play}"))
}

#[tokio::test]
async fn syncs_subtitles_to_speech() {
    if !have_flite() {
        eprintln!("ffmpeg with the flite filter isn't installed; skipping");
        return;
    }
    let data = tempfile::tempdir().unwrap();
    let media = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let movie_dir = media.path().join("Movie (2020)");
    std::fs::create_dir_all(&movie_dir).unwrap();
    let lines = script();
    make_video(&movie_dir.join("Movie (2020).mkv"), &lines, work.path());
    // Downloaded subtitles made for a release with 4 seconds more at the
    // start: every line comes 4 seconds late.
    std::fs::write(movie_dir.join("Movie (2020).en.srt"), srt(&lines, 4.0)).unwrap();

    let mut config = Config::default();
    config.server.data_dir = Some(data.path().to_path_buf());
    config.scanner.interval_minutes = 0;
    let state = watchip_server::build_state(config).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, watchip_server::app(state))
            .await
            .unwrap()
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
            Some(json!({"name": "Movies", "kind": "movies", "paths": [media.path().to_string_lossy()]})),
        )
        .await;
    let library_id = library["id"].as_i64().unwrap();
    let mut item_id = None;
    for _ in 0..100 {
        let lib = server
            .send(
                reqwest::Method::GET,
                &format!("/api/libraries/{library_id}"),
                None,
            )
            .await;
        if lib["task"].is_null() {
            let items = server
                .send(
                    reqwest::Method::GET,
                    &format!("/api/libraries/{library_id}/items"),
                    None,
                )
                .await;
            item_id = items["items"][0]["id"].as_i64();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let item_id = item_id.expect("movie was scanned");

    let play = server.play(item_id).await;
    let external = track(&play, true)["id"].as_str().unwrap().to_string();
    let embedded = track(&play, false)["id"].as_str().unwrap().to_string();
    assert!(track(&play, true)["timing"].is_null(), "{play}");

    // The player's first showing of the file syncs it.
    let synced = server.sync(item_id, &play, &external, true).await;
    assert_eq!(synced["result"], "synced", "{synced}");
    let offset = synced["timing"]["offset"].as_f64().unwrap();
    assert!((offset + 4.0).abs() < 0.4, "{synced}");
    assert_eq!(synced["timing"]["speed"], 1.0);
    assert_eq!(synced["timing"]["manual"], false);
    assert_eq!(synced["timing"]["sync"], "synced");

    // Only once, and the timing comes with the track from then on.
    let again = server.sync(item_id, &play, &external, true).await;
    assert_eq!(again["result"], "skipped", "{again}");
    let play = server.play(item_id).await;
    assert_eq!(track(&play, true)["timing"], synced["timing"], "{play}");

    // Timing set by hand is kept, and automatic syncing leaves it alone.
    let manual = server
        .send(
            reqwest::Method::PUT,
            &format!("/api/items/{item_id}/subtitles/timing"),
            Some(json!({"session_id": play["session_id"], "track": external, "offset": -3.5})),
        )
        .await;
    assert_eq!(manual["offset"], -3.5);
    assert_eq!(manual["manual"], true);
    let skipped = server.sync(item_id, &play, &external, true).await;
    assert_eq!(skipped["result"], "skipped");
    assert_eq!(skipped["timing"]["offset"], -3.5);

    // Chromecasts get the cues moved by the server.
    let url = format!(
        "{}{}",
        server.base,
        track(&play, true)["url"].as_str().unwrap()
    );
    let first_cue = |vtt: String| {
        vtt.lines()
            .find(|l| l.contains("-->"))
            .map(|l| l.to_string())
            .unwrap()
    };
    let get = |url: String| {
        let http = server.http.clone();
        async move { http.get(url).send().await.unwrap().text().await.unwrap() }
    };
    let original = first_cue(get(url.clone()).await);
    let moved = first_cue(get(format!("{url}?offset=-3.5&speed=1")).await);
    let seconds = |line: &str| {
        let t = line.split(" --> ").next().unwrap();
        t.split(':').fold(0.0, |total, part| {
            total * 60.0 + part.parse::<f64>().unwrap()
        })
    };
    assert!(
        (seconds(&original) - 3.5 - seconds(&moved)).abs() < 0.002,
        "{original} / {moved}"
    );

    // Embedded subtitles aren't synced automatically, but can be on request,
    // and these are in sync already.
    let skipped = server.sync(item_id, &play, &embedded, true).await;
    assert_eq!(skipped["result"], "skipped");
    assert!(skipped["timing"].is_null());
    let checked = server.sync(item_id, &play, &embedded, false).await;
    assert_eq!(checked["result"], "in_sync", "{checked}");
    assert_eq!(checked["timing"]["offset"], 0.0);

    // Asking again on a file set by hand syncs it after all.
    let resynced = server.sync(item_id, &play, &external, false).await;
    assert_eq!(resynced["result"], "synced");
    assert_eq!(resynced["timing"]["manual"], false);
    assert!((resynced["timing"]["offset"].as_f64().unwrap() + 4.0).abs() < 0.4);
}
