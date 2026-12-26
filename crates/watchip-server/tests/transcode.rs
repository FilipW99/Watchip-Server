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
    // This is about encoding; copying the video is tested in remux.rs.
    config.transcode.remux = false;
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
    assert_eq!(play["copy_video"], false, "{play}");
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

/// Where a segment's audio starts and how long it lasts, and how much of it
/// is silence at the start.
fn audio_times(path: &Path) -> (f64, f64, f64) {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "a:0"])
        .args(["-show_entries", "stream=start_time,duration", "-of", "json"])
        .arg(path)
        .output()
        .unwrap();
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    let stream = &value["streams"][0];
    let get = |key: &str| stream[key].as_str().unwrap().parse::<f64>().unwrap();
    (get("start_time"), get("duration"), leading_silence(path))
}

/// Seconds of silence at the start of a file's audio.
fn leading_silence(path: &Path) -> f64 {
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostats", "-i"])
        .arg(path)
        .args([
            "-map",
            "0:a:0",
            "-af",
            "silencedetect=noise=-50dB:duration=0.1",
        ])
        .args(["-f", "null", "-"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&output.stderr);
    let value = |key: &str| {
        log.split(key)
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|v| v.parse::<f64>().ok())
    };
    match value("silence_start: ") {
        Some(start) if start < 0.1 => value("silence_end: ").unwrap_or(0.0),
        _ => 0.0,
    }
}

/// An audio track that starts 20 seconds in: segments before it are
/// silent, and the one where it starts begins with silence.
#[tokio::test]
async fn plays_silence_until_late_audio() {
    use watchip_server::media::probe::first_packet_secs;
    use watchip_server::playback::hls::{HlsStream, TranscodePlan, Transcoder};

    if !have_ffmpeg() {
        eprintln!("ffmpeg not installed; skipping");
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let source = work.path().join("late.mkv");
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25"])
        .args(["-itsoffset", "20", "-f", "lavfi"])
        .args(["-i", "sine=frequency=440:sample_rate=48000"])
        .args(["-t", "40", "-map", "0:v", "-map", "1:a"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "50"])
        .args(["-c:a", "flac"])
        .arg(&source)
        .status()
        .unwrap();
    assert!(status.success());

    let ffprobe = which::which("ffprobe").unwrap();
    let audio_start = first_packet_secs(&ffprobe, &source, 1)
        .await
        .unwrap()
        .expect("the audio track has packets");
    assert!((audio_start - 20.0).abs() < 0.05, "{audio_start}");

    let plan = TranscodePlan {
        encoder: "libx264".into(),
        x264_preset: "ultrafast".into(),
        x264_crf: 23,
        segment_secs: 6,
        video_stream: Some(0),
        audio_stream: Some(1),
        source_width: Some(320),
        source_height: Some(180),
        max_width: 1920,
        max_video_bitrate_kbps: 4_000,
        audio_bitrate_kbps: 128,
        tonemap: false,
        cuda: None,
        burn_in: None,
        copy_video: None,
        copy_audio: None,
        audio_start_secs: audio_start,
    };
    let transcoder = Transcoder {
        ffmpeg: which::which("ffmpeg").unwrap(),
        ffprobe: which::which("ffprobe").unwrap(),
        cuda: None,
    };
    let stream = HlsStream::new(work.path().join("session"), source, plan, 40.0, transcoder);

    let (video0, _) = probe_times(&stream.segment(0).await.unwrap());
    // Segment 3 (18 to 24 s) is where the audio starts: a new run of ffmpeg
    // makes it after the silent one stopped at segment 2.
    for (index, silence) in [(0, 6.0), (1, 6.0), (2, 6.0), (3, 2.0), (4, 0.0), (6, 0.0)] {
        let segment = stream.segment(index).await.unwrap();
        let (video, video_length) = probe_times(&segment);
        let (audio, audio_length, leading) = audio_times(&segment);
        assert!(
            (video - video0 - 6.0 * index as f64).abs() < 0.1,
            "segment {index} starts at {video}"
        );
        assert!(
            (audio - video).abs() < 0.1 && (audio_length - video_length).abs() < 0.3,
            "segment {index}: audio from {audio} for {audio_length}, video from {video} for \
             {video_length}"
        );
        assert!(
            (leading - silence).abs() < 0.15,
            "segment {index} starts with {leading} s of silence, expected {silence}"
        );
    }
    stream.shutdown().await;
}

/// Decoding on an NVIDIA card, faked: a script standing in for ffmpeg fails
/// the way the card does for some formats (`failure`) when asked to decode
/// there, and runs the real ffmpeg otherwise. Each call is logged.
/// `frame_log` has ffmpeg list the frames it encodes.
#[cfg(unix)]
async fn falls_back_from_the_card(failure: &str, frame_log: bool) {
    use std::os::unix::fs::PermissionsExt;
    use watchip_server::playback::hls::{CudaFilters, HlsStream, TranscodePlan, Transcoder};

    if !have_ffmpeg() {
        eprintln!("ffmpeg not installed; skipping");
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let calls = work.path().join("calls.log");
    let fake = work.path().join("ffmpeg");
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> '{calls}'\ncase \" $* \" in\n  *\" -hwaccel cuda \"*) {failure} ;;\nesac\nexec '{real}' \"$@\"\n",
        calls = calls.display(),
        real = which::which("ffmpeg").unwrap().display(),
    );
    std::fs::write(&fake, script).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

    let source = work.path().join("clip.mkv");
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25"])
        .args(["-t", "30", "-c:v", "libx264", "-preset", "ultrafast"])
        .arg(&source)
        .status()
        .unwrap();
    assert!(status.success());

    let plan = TranscodePlan {
        encoder: "libx264".into(),
        x264_preset: "ultrafast".into(),
        x264_crf: 23,
        segment_secs: 6,
        video_stream: Some(0),
        audio_stream: None,
        source_width: Some(640),
        source_height: Some(360),
        max_width: 1920,
        max_video_bitrate_kbps: 4_000,
        audio_bitrate_kbps: 128,
        tonemap: false,
        cuda: Some(CudaFilters {
            tonemap: false,
            frame_log,
        }),
        burn_in: None,
        copy_video: None,
        copy_audio: None,
        audio_start_secs: 0.0,
    };
    let transcoder = Transcoder {
        ffmpeg: fake,
        ffprobe: "ffprobe".into(),
        cuda: None,
    };
    let stream = HlsStream::new(work.path().join("session"), source, plan, 30.0, transcoder);

    // The card fails at segment 3; the processor takes over from there.
    let segment = stream
        .segment(3)
        .await
        .expect("segment 3 after falling back");
    assert!(stream.fell_back_to_processor());
    let (start3, duration3) = probe_times(&segment);
    assert!((duration3 - 6.0).abs() < 0.2, "segment 3 lasts {duration3}");
    // Seeking back starts ffmpeg again, on the processor.
    let segment = stream.segment(0).await.expect("segment 0");
    let (start0, duration0) = probe_times(&segment);
    assert!((duration0 - 6.0).abs() < 0.2, "segment 0 lasts {duration0}");
    assert!((start3 - start0 - 18.0).abs() < 0.1);

    let calls = std::fs::read_to_string(&calls).unwrap();
    let calls: Vec<&str> = calls.lines().collect();
    assert_eq!(calls.len(), 3, "{calls:#?}");
    assert!(calls[0].contains("-hwaccel cuda") && calls[0].contains("-start_number 3"));
    assert!(!calls[1].contains("-hwaccel") && calls[1].contains("-start_number 3"));
    assert!(!calls[2].contains("-hwaccel") && calls[2].contains("-start_number 0"));
    assert!(calls[1].contains("scale=w=") && !calls[1].contains("scale_cuda"));
    stream.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn falls_back_when_the_card_fails() {
    falls_back_from_the_card(
        "echo 'Impossible to convert between the formats supported by the filter' >&2; exit 1",
        false,
    )
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn falls_back_when_the_card_hangs() {
    let started = std::time::Instant::now();
    falls_back_from_the_card("exec sleep 600", true).await;
    if have_ffmpeg() {
        assert!(started.elapsed() >= Duration::from_secs(10));
    }
}

/// A card that takes long over its first segment but keeps encoding frames
/// (as while waiting for audio that starts late) is left to carry on: here
/// it fails after 14 seconds, past the 10 that count as a stall.
#[cfg(unix)]
#[tokio::test]
async fn waits_for_a_slow_card_that_keeps_encoding() {
    let started = std::time::Instant::now();
    falls_back_from_the_card(
        r#"log=; previous=
    for arg in "$@"; do
      [ "$previous" = "-stats_enc_post:v:0" ] && log="$arg"
      previous="$arg"
    done
    for second in 1 2 3 4 5 6 7 8 9 10 11 12 13 14; do echo "$second" >> "$log"; sleep 1; done
    exit 1"#,
        true,
    )
    .await;
    if have_ffmpeg() {
        assert!(started.elapsed() >= Duration::from_secs(14));
    }
}
