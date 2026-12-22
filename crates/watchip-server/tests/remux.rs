//! Copying video into HLS (remuxing) against a real ffmpeg. Skipped when
//! ffmpeg isn't installed.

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

fn ffmpeg(args: &[&str], output: &Path) {
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(args)
        .arg(output)
        .status()
        .unwrap();
    assert!(status.success(), "ffmpeg {args:?}");
}

/// A 60-second H.264 video (Main profile, B-frames) with keyframes at
/// irregular times, as encoders place them at scene changes.
const KEYFRAMES: &str = "0,2.5,4,9.3,13,20.1,21,27.7,33,34.5,41,48.2,55";

fn make_video(path: &Path, audio_codec: &str, extra: &[&str]) {
    let mut args = vec![
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=640x360:rate=24000/1001",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=48000",
        "-t",
        "60",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-profile:v",
        "main",
        "-x264-params",
        "keyint=1000:scenecut=0:bframes=3",
        "-force_key_frames",
        KEYFRAMES,
        "-c:a",
        audio_codec,
    ];
    args.extend_from_slice(extra);
    ffmpeg(&args, path);
}

/// Like `make_video` with AAC audio, but the audio starts 26 seconds in.
fn make_late_video(path: &Path) {
    let args = [
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=640x360:rate=24000/1001",
        "-itsoffset",
        "26",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=48000",
        "-t",
        "60",
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-profile:v",
        "main",
        "-x264-params",
        "keyint=1000:scenecut=0:bframes=3",
        "-force_key_frames",
        KEYFRAMES,
        "-c:a",
        "aac",
    ];
    ffmpeg(&args, path);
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

struct Probe {
    codec: String,
    profile: String,
    start: f64,
    duration: f64,
}

/// The first video and audio stream of a segment, and whether its first
/// video packet is a keyframe.
fn probe(path: &Path) -> (Probe, Option<Probe>, bool) {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries"])
        .args(["stream=codec_type,codec_name,profile,start_time,duration"])
        .args(["-of", "json"])
        .arg(path)
        .output()
        .unwrap();
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    let stream = |kind: &str| {
        value["streams"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["codec_type"] == kind)
            .map(|s| Probe {
                codec: s["codec_name"].as_str().unwrap().to_string(),
                profile: s["profile"].as_str().unwrap_or_default().to_string(),
                start: s["start_time"].as_str().unwrap().parse().unwrap(),
                duration: s["duration"].as_str().unwrap().parse().unwrap(),
            })
    };
    let first = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0"])
        .args(["-show_entries", "packet=flags", "-read_intervals", "%+#1"])
        .args(["-of", "csv=p=0"])
        .arg(path)
        .output()
        .unwrap();
    let keyframe = String::from_utf8_lossy(&first.stdout).starts_with('K');
    (stream("video").unwrap(), stream("audio"), keyframe)
}

/// The EXTINF lengths of a media playlist.
fn lengths(playlist: &str) -> Vec<f64> {
    playlist
        .lines()
        .filter_map(|l| l.strip_prefix("#EXTINF:"))
        .map(|l| l.trim_end_matches(',').parse().unwrap())
        .collect()
}

#[tokio::test]
async fn copies_video_into_hls() {
    if !have_ffmpeg() {
        eprintln!("ffmpeg not installed; skipping");
        return;
    }
    let data = tempfile::tempdir().unwrap();
    let media = tempfile::tempdir().unwrap();
    let folder = |name: &str| {
        let dir = media.path().join(format!("{name} (2020)"));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(format!("{name} (2020).mkv"))
    };
    // AC-3 audio, which browsers don't play.
    make_video(&folder("Surround"), "ac3", &[]);
    // AAC audio: only the container is the problem.
    make_video(&folder("Stereo"), "aac", &[]);
    make_late_video(&folder("Late"));
    // Written to a pipe: no Cues, so the video gets encoded.
    let no_index = folder("Streamed");
    let piped = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "ffmpeg -hide_banner -loglevel error -f lavfi -i testsrc2=size=640x360:rate=25 \
             -t 20 -c:v libx264 -preset ultrafast -f matroska - > '{}'",
            no_index.display()
        ))
        .status();
    let have_pipe = piped.is_ok_and(|s| s.success());

    let mut config = Config::default();
    config.server.data_dir = Some(data.path().to_path_buf());
    config.scanner.interval_minutes = 0;
    config.transcode.video_encoder = "libx264".into();
    config.transcode.x264_preset = "ultrafast".into();
    let state = watchip_server::build_state(config).await.unwrap();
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
    let mut items = Vec::new();
    for _ in 0..200 {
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
            let list: Value = http
                .get(format!("{base}/api/libraries/{library_id}/items"))
                .bearer_auth(&token)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            items = list["items"].as_array().unwrap().clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let item = |title: &str| {
        items
            .iter()
            .find(|i| i["title"] == title)
            .unwrap_or_else(|| panic!("{title} wasn't scanned: {items:?}"))["id"]
            .as_i64()
            .unwrap()
    };
    // A browser: MP4 and WebM, H.264 and AAC.
    let browser =
        json!({"containers": ["mp4", "webm"], "video_codecs": ["h264"], "audio_codecs": ["aac"]});
    let play = async |id: i64, extra: Value| -> Value {
        let mut body = json!({"capabilities": browser});
        for (key, value) in extra.as_object().unwrap() {
            body[key] = value.clone();
        }
        http.post(format!("{base}/api/items/{id}/play"))
            .bearer_auth(&token)
            .json(&body)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    };
    let get = async |url: String| -> reqwest::Response {
        let response = http.get(&url).send().await.unwrap();
        assert_eq!(response.status().as_u16(), 200, "{url}");
        response
    };

    // MKV with AC-3: the video is copied, the audio converted.
    let surround = play(item("Surround"), json!({})).await;
    assert_eq!(surround["method"], "hls", "{surround}");
    assert_eq!(surround["copy_video"], true, "{surround}");
    assert_eq!(surround["copy_audio"], false, "{surround}");
    let master = get(format!("{base}{}", surround["url"].as_str().unwrap()))
        .await
        .text()
        .await
        .unwrap();
    assert!(master.contains("RESOLUTION=640x360"), "{master}");
    assert!(
        master.contains("CODECS=\"avc1.4d401e,mp4a.40.2\""),
        "Main profile level 3.0: {master}"
    );

    let session = surround["session_id"].as_str().unwrap();
    let hls = format!("{base}/api/play/{session}/hls");
    let playlist = get(format!("{hls}/main.m3u8")).await.text().await.unwrap();
    let lengths = lengths(&playlist);
    // Segments of at least 6 seconds, each starting on a keyframe.
    let starts: Vec<f64> = lengths
        .iter()
        .scan(0.0, |start, length| {
            let this = *start;
            *start += length;
            Some(this)
        })
        .collect();
    assert_eq!(lengths.len(), 8, "{playlist}");
    assert!(lengths[..7].iter().all(|l| *l >= 6.0), "{lengths:?}");
    assert!((lengths.iter().sum::<f64>() - 60.0).abs() < 0.1);
    assert!(playlist.contains("#EXT-X-TARGETDURATION:11"), "{playlist}");

    let out = tempfile::tempdir().unwrap();
    let fetch = async |index: usize| {
        let bytes = get(format!("{hls}/{index}.ts"))
            .await
            .bytes()
            .await
            .unwrap();
        let path = out.path().join(format!("{index}.ts"));
        std::fs::write(&path, bytes).unwrap();
        probe(&path)
    };
    let (video0, audio0, key0) = fetch(0).await;
    assert!(key0);
    assert_eq!(video0.codec, "h264");
    assert_eq!(
        video0.profile, "Main",
        "copied, not encoded again (x264 would make High)"
    );
    assert_eq!(audio0.unwrap().codec, "aac");
    // Jumping ahead restarts ffmpeg there; every segment starts with its
    // keyframe at the time the playlist says, on one timeline.
    for index in [5, 6, 1, 2, 7] {
        let (video, audio, keyframe) = fetch(index).await;
        assert!(keyframe, "segment {index} starts with a keyframe");
        let offset = video.start - video0.start;
        assert!(
            (offset - starts[index]).abs() < 0.002,
            "segment {index} starts at {offset}, playlist says {}",
            starts[index]
        );
        assert!(
            (video.duration - lengths[index]).abs() < 0.05,
            "segment {index} lasts {}, playlist says {}",
            video.duration,
            lengths[index]
        );
        // Audio is cut where the muxer interleaves it, a frame or two
        // around the keyframe.
        let audio = audio.unwrap();
        assert!(
            (audio.start - video.start).abs() < 0.25,
            "segment {index}: audio starts at {}, video at {}",
            audio.start,
            video.start
        );
    }
    let stopped: Value = http
        .delete(format!("{base}/api/play/{session}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(stopped["ok"], true);

    // MKV with AAC: both copied.
    let stereo = play(item("Stereo"), json!({})).await;
    assert_eq!(stereo["copy_video"], true, "{stereo}");
    assert_eq!(stereo["copy_audio"], true, "{stereo}");
    let session = stereo["session_id"].as_str().unwrap();
    let master = get(format!("{base}/api/play/{session}/hls/master.m3u8"))
        .await
        .text()
        .await
        .unwrap();
    assert!(
        master.contains("CODECS=\"avc1.4d401e,mp4a.40.2\""),
        "{master}"
    );
    let bytes = get(format!("{base}/api/play/{session}/hls/3.ts"))
        .await
        .bytes()
        .await
        .unwrap();
    std::fs::write(out.path().join("stereo.ts"), bytes).unwrap();
    let (video, audio, keyframe) = probe(&out.path().join("stereo.ts"));
    assert!(keyframe && video.profile == "Main");
    assert_eq!(audio.unwrap().codec, "aac");

    // AAC that starts 26 seconds in: converted, so that silence can come
    // first. Segments 0 and 1 are silent, segment 2 (20.1 to 27.7 s) starts
    // with silence.
    let late = play(item("Late"), json!({})).await;
    assert_eq!(late["copy_video"], true, "{late}");
    assert_eq!(late["copy_audio"], false, "{late}");
    let session = late["session_id"].as_str().unwrap();
    for (index, silence) in [(0, 9.301), (1, 10.802), (2, 26.0 - 20.103), (3, 0.0)] {
        let bytes = get(format!("{base}/api/play/{session}/hls/{index}.ts"))
            .await
            .bytes()
            .await
            .unwrap();
        let path = out.path().join(format!("late{index}.ts"));
        std::fs::write(&path, bytes).unwrap();
        let (video, audio, keyframe) = probe(&path);
        let audio = audio.unwrap_or_else(|| panic!("segment {index} has audio"));
        assert!(keyframe && video.profile == "Main");
        assert!(
            (audio.start - video.start).abs() < 0.25
                && (audio.duration - video.duration).abs() < 0.3,
            "segment {index}: audio from {} for {}, video from {} for {}",
            audio.start,
            audio.duration,
            video.start,
            video.duration
        );
        let leading = leading_silence(&path);
        assert!(
            (leading - silence).abs() < 0.15,
            "segment {index} starts with {leading} s of silence, expected {silence}"
        );
    }

    // Asking for a transcode encodes everything.
    let forced = play(item("Stereo"), json!({"force_transcode": true})).await;
    assert_eq!(forced["method"], "hls");
    assert_eq!(forced["copy_video"], false, "{forced}");
    assert_eq!(forced["copy_audio"], false, "{forced}");

    // Without a keyframe index the video is encoded.
    if have_pipe {
        let streamed = play(item("Streamed"), json!({})).await;
        assert_eq!(streamed["method"], "hls", "{streamed}");
        assert_eq!(streamed["copy_video"], false, "{streamed}");
    }
}
