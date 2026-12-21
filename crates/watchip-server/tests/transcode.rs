//! HLS transcoding against a real ffmpeg. Skipped when ffmpeg isn't installed.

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

/// Start time and duration of a media file, per ffprobe.
fn probe_times(path: &Path) -> (f64, f64) {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=start_time,duration",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .unwrap();
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    let get = |key: &str| {
        value["format"][key]
            .as_str()
            .unwrap()
            .parse::<f64>()
            .unwrap()
    };
    (get("start_time"), get("duration"))
}

#[tokio::test]
async fn transcodes_and_seeks() {
    if !have_ffmpeg() {
        eprintln!("ffmpeg not installed; skipping");
        return;
    }
    let data = tempfile::tempdir().unwrap();
    let media = tempfile::tempdir().unwrap();
    let movie_dir = media.path().join("Clip (2020)");
    std::fs::create_dir_all(&movie_dir).unwrap();
    let source = movie_dir.join("Clip (2020).mkv");
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25"])
        .args(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"])
        .args([
            "-t",
            "40",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "250",
        ])
        .args(["-c:a", "ac3"])
        .arg(&source)
        .status()
        .unwrap();
    assert!(status.success());

    let mut config = Config::default();
    config.server.data_dir = Some(data.path().to_path_buf());
    config.scanner.interval_minutes = 0;
    config.transcode.video_encoder =
        std::env::var("WATCHIP_TEST_ENCODER").unwrap_or_else(|_| "libx264".into());
    config.transcode.x264_preset = "ultrafast".into();
    let state = watchip_server::build_state(config).await.unwrap();
    assert!(state.ffmpeg.is_some());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, watchip_server::app(state))
            .await
            .unwrap()
    });
    let base = format!("http://{addr}");
    let http = reqwest::Client::new();

    let login: Value = http
        .post(format!("{base}/api/setup"))
        .json(&json!({"username": "admin", "password": "secret123"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let token = login["token"].as_str().unwrap().to_string();
    let library: Value = http
        .post(format!("{base}/api/libraries"))
        .bearer_auth(&token)
        .json(
            &json!({"name": "Movies", "kind": "movies", "paths": [media.path().to_string_lossy()]}),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let library_id = library["id"].as_i64().unwrap();

    let mut items = Value::Null;
    for _ in 0..100 {
        let lib: Value = http
            .get(format!("{base}/api/libraries/{library_id}"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if lib["task"].is_null() {
            items = http
                .get(format!("{base}/api/libraries/{library_id}/items"))
                .bearer_auth(&token)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let item_id = items["items"][0]["id"].as_i64().expect("movie was scanned");

    // A browser that only plays mp4 gets HLS for an MKV with AC-3 audio.
    let play: Value = http
        .post(format!("{base}/api/items/{item_id}/play"))
        .bearer_auth(&token)
        .json(&json!({"capabilities": {"containers": ["mp4"], "video_codecs": ["h264"], "audio_codecs": ["aac"]}}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(play["method"], "hls", "{play}");
    assert!((play["duration_secs"].as_f64().unwrap() - 40.0).abs() < 0.5);
    let master = http
        .get(format!("{base}{}", play["url"].as_str().unwrap()))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(master.contains("main.m3u8"), "{master}");
    assert!(master.contains("RESOLUTION=640x360"), "{master}");

    let session = play["session_id"].as_str().unwrap();
    let hls_base = format!("{base}/api/play/{session}/hls");
    let playlist = http
        .get(format!("{hls_base}/main.m3u8"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(playlist.matches(".ts").count(), 7, "{playlist}");

    let out = tempfile::tempdir().unwrap();
    let fetch = async |index: u32| {
        let response = http
            .get(format!("{hls_base}/{index}.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200, "segment {index}");
        assert_eq!(response.headers()["content-type"], "video/mp2t");
        let path = out.path().join(format!("{index}.ts"));
        std::fs::write(&path, response.bytes().await.unwrap()).unwrap();
        probe_times(&path)
    };

    let (start0, duration0) = fetch(0).await;
    assert!((duration0 - 6.0).abs() < 0.2, "segment 0 lasts {duration0}");
    // Jumping ahead restarts ffmpeg at the requested segment; its timestamps
    // must line up with the playlist.
    let (start5, duration5) = fetch(5).await;
    assert!(
        (start5 - start0 - 30.0).abs() < 0.1,
        "segment 5 starts at {start5}, segment 0 at {start0}"
    );
    assert!((duration5 - 6.0).abs() < 0.2, "segment 5 lasts {duration5}");
    // The last, shorter segment.
    let (start6, duration6) = fetch(6).await;
    assert!((start6 - start0 - 36.0).abs() < 0.1);
    assert!(
        (duration6 - 4.0).abs() < 0.3,
        "last segment lasts {duration6}"
    );
    // Seeking back.
    let (start1, _) = fetch(1).await;
    assert!((start1 - start0 - 6.0).abs() < 0.1);

    let stopped: Value = http
        .delete(format!("{base}/api/play/{session}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(stopped["ok"], true);
    let response = http
        .get(format!("{hls_base}/main.m3u8"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 404);
}
