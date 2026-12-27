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
    let (mut video, mut audio) = (stream("video").unwrap(), stream("audio"));
    if path.extension().is_some_and(|e| e == "mp4") {
        // A fragmented MP4 segment knows nothing of its length: measure
        // its packets.
        (video.start, video.duration) = packet_span(path, "v:0");
        if let Some(audio) = &mut audio {
            (audio.start, audio.duration) = packet_span(path, "a:0");
        }
    }
    (video, audio, keyframe)
}

/// From the earliest packet of a stream to the end of the latest.
fn packet_span(path: &Path, stream: &str) -> (f64, f64) {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", stream])
        .args(["-show_entries", "packet=pts_time,duration_time"])
        .args(["-of", "csv=p=0"])
        .arg(path)
        .output()
        .unwrap();
    let (mut start, mut end) = (f64::INFINITY, f64::NEG_INFINITY);
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut fields = line.split(',').map(|f| f.parse::<f64>().unwrap_or(0.0));
        let (pts, duration) = (fields.next().unwrap(), fields.next().unwrap_or(0.0));
        start = start.min(pts);
        end = end.max(pts + duration);
    }
    (start, end - start)
}

/// The EXTINF lengths of a media playlist.
fn lengths(playlist: &str) -> Vec<f64> {
    playlist
        .lines()
        .filter_map(|l| l.strip_prefix("#EXTINF:"))
        .map(|l| l.trim_end_matches(',').parse().unwrap())
        .collect()
}

/// A Watchip server with one movie library over `media`, scanned.
struct Server {
    base: String,
    token: String,
    http: reqwest::Client,
    items: Vec<Value>,
}

impl Server {
    async fn start(data: &Path, media: &Path) -> Server {
        let mut config = Config::default();
        config.server.data_dir = Some(data.to_path_buf());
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
            .json(&json!({"name": "Movies", "kind": "movies", "paths": [media.to_string_lossy()]}))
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
        Server {
            base,
            token,
            http,
            items,
        }
    }

    fn item(&self, title: &str) -> i64 {
        let items = &self.items;
        items
            .iter()
            .find(|i| i["title"] == title)
            .unwrap_or_else(|| panic!("{title} wasn't scanned: {items:?}"))["id"]
            .as_i64()
            .unwrap()
    }

    async fn play(&self, id: i64, capabilities: &Value, extra: Value) -> Value {
        let mut body = json!({"capabilities": capabilities});
        for (key, value) in extra.as_object().unwrap() {
            body[key] = value.clone();
        }
        self.http
            .post(format!("{}/api/items/{id}/play", self.base))
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn get(&self, url: &str) -> reqwest::Response {
        let response = self.http.get(url).send().await.unwrap();
        assert_eq!(response.status().as_u16(), 200, "{url}");
        response
    }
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

    let server = Server::start(data.path(), media.path()).await;
    let base = server.base.clone();
    let http = server.http.clone();
    let item = |title: &str| server.item(title);
    // A browser: MP4 and WebM, H.264 and AAC.
    let browser =
        json!({"containers": ["mp4", "webm"], "video_codecs": ["h264"], "audio_codecs": ["aac"]});
    let play = async |id: i64, extra: Value| -> Value { server.play(id, &browser, extra).await };
    let get = async |url: String| -> reqwest::Response { server.get(&url).await };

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
    // keyframe at the time the playlist says, on one timeline. The playlist
    // starts at the file's start time (a few milliseconds before the video
    // here, as ffmpeg's AC-3 encoder starts the audio early).
    let lead = video_lead(&folder("Surround"), false);
    for index in [5, 6, 1, 2, 7] {
        let (video, audio, keyframe) = fetch(index).await;
        assert!(keyframe, "segment {index} starts with a keyframe");
        let offset = video.start - video0.start + lead;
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

    // Without a keyframe index the file is read through for its keyframes,
    // and the video copied all the same.
    if have_pipe {
        let streamed = play(item("Streamed"), json!({})).await;
        assert_eq!(streamed["method"], "hls", "{streamed}");
        assert_eq!(streamed["copy_video"], true, "{streamed}");
        let session = streamed["session_id"].as_str().unwrap();
        let bytes = get(format!("{base}/api/play/{session}/hls/1.ts"))
            .await
            .bytes()
            .await
            .unwrap();
        std::fs::write(out.path().join("streamed.ts"), bytes).unwrap();
        let (_, _, keyframe) = probe(&out.path().join("streamed.ts"));
        assert!(keyframe);
    }
}

fn have_encoder(name: &str) -> bool {
    Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(name))
}

/// Like `make_video`, with HEVC video (IDR frames at `KEYFRAMES`), and the
/// audio starting 26 seconds in when `late`.
fn make_hevc(path: &Path, audio_codec: &str, late: bool) {
    let mut args = vec!["-f", "lavfi", "-i", "testsrc2=size=640x360:rate=24000/1001"];
    if late {
        args.extend(["-itsoffset", "26"]);
    }
    args.extend([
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
        "libx265",
        "-preset",
        "ultrafast",
        "-forced-idr",
        "1",
        "-x265-params",
        "keyint=1000:min-keyint=1000:scenecut=0:bframes=3:log-level=error",
        "-force_key_frames",
        KEYFRAMES,
        "-c:a",
        audio_codec,
    ]);
    ffmpeg(&args, path);
}

/// A 60-second HEVC video with open-GOP keyframes (CRA pictures, as x265
/// makes by default) every 7 seconds: frames that come after a keyframe in
/// decode order show before it, so a segment's audio, cut at the
/// keyframe's decode time, ends before the segment's last frame shows.
fn make_open_gop_hevc(path: &Path, audio_codec: &str) {
    let args = [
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
        "libx265",
        "-preset",
        "ultrafast",
        "-x265-params",
        "keyint=168:min-keyint=168:scenecut=0:bframes=4:open-gop=1:log-level=error",
        "-c:a",
        audio_codec,
    ];
    ffmpeg(&args, path);
}

/// Copies a file's streams into another container.
fn remux(from: &Path, to: &Path) {
    let from = from.to_string_lossy().into_owned();
    ffmpeg(&["-i", &from, "-map", "0", "-c", "copy"], to);
}

/// Copies `from` into `to` with its timestamps starting `seconds` later.
fn shift(from: &Path, to: &Path, seconds: f64) {
    let from = from.to_string_lossy().into_owned();
    let offset = seconds.to_string();
    let args = [
        "-i",
        &from,
        "-map",
        "0",
        "-c",
        "copy",
        "-output_ts_offset",
        &offset,
    ];
    ffmpeg(&args, to);
}

/// Where a file's video starts after its start time, as ffmpeg reads it:
/// the playlist starts at the file's start time.
fn video_lead(path: &Path, generate_pts: bool) -> f64 {
    let mut command = Command::new("ffprobe");
    command.args(["-v", "error"]);
    if generate_pts {
        command.args(["-fflags", "+genpts"]);
    }
    let output = command
        .args(["-select_streams", "v:0", "-read_intervals", "%+#1"])
        .args(["-show_entries", "packet=pts_time:format=start_time"])
        .args(["-of", "json"])
        .arg(path)
        .output()
        .unwrap();
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    let number = |v: &Value| v.as_str().unwrap().parse::<f64>().unwrap();
    number(&value["packets"][0]["pts_time"]) - number(&value["format"]["start_time"])
}

/// Fetches segments of a copied stream out of order (so that ffmpeg
/// restarts) and checks that each starts with a keyframe where the playlist
/// says, with the audio alongside. `lead` is where the video starts in the
/// first segment. Returns the playlist.
async fn check_copied(server: &Server, session: &str, lead: f64, out: &Path, name: &str) -> String {
    let hls = format!("{}/api/play/{session}/hls", server.base);
    let playlist = server
        .get(&format!("{hls}/main.m3u8"))
        .await
        .text()
        .await
        .unwrap();
    let fmp4 = playlist.contains("#EXT-X-MAP:URI=\"init.mp4\"");
    let init = match fmp4 {
        true => server
            .get(&format!("{hls}/init.mp4"))
            .await
            .bytes()
            .await
            .unwrap()
            .to_vec(),
        false => Vec::new(),
    };
    let extension = if fmp4 { "m4s" } else { "ts" };
    let lengths = lengths(&playlist);
    let starts: Vec<f64> = lengths
        .iter()
        .scan(0.0, |start, length| {
            let this = *start;
            *start += length;
            Some(this)
        })
        .collect();
    let fetch = async |index: usize| {
        let bytes = server
            .get(&format!("{hls}/{index}.{extension}"))
            .await
            .bytes()
            .await
            .unwrap();
        if fmp4 {
            assert_eq!(&bytes[4..8], b"moof", "{name} {index}: media only");
        }
        let path = out.join(format!(
            "{name}-{index}.{}",
            if fmp4 { "mp4" } else { "ts" }
        ));
        std::fs::write(&path, [init.as_slice(), &bytes].concat()).unwrap();
        probe(&path)
    };
    let (video0, _, key0) = fetch(0).await;
    assert!(key0, "{name}: segment 0 starts with a keyframe");
    let count = lengths.len();
    for index in [5, 6, 1, 2, count - 1] {
        let (video, audio, keyframe) = fetch(index).await;
        assert!(keyframe, "{name}: segment {index} starts with a keyframe");
        let offset = video.start - video0.start + lead;
        assert!(
            (offset - starts[index]).abs() < 0.002,
            "{name}: segment {index} starts at {offset}, playlist says {}",
            starts[index]
        );
        assert!(
            (video.duration - lengths[index]).abs() < 0.05,
            "{name}: segment {index} lasts {}, playlist says {}",
            video.duration,
            lengths[index]
        );
        let audio = audio.unwrap_or_else(|| panic!("{name}: segment {index} has audio"));
        assert!(
            (audio.start - video.start).abs() < 0.25,
            "{name}: segment {index}: audio starts at {}, video at {}",
            audio.start,
            video.start
        );
    }
    playlist
}

#[tokio::test]
async fn copies_hevc_mpeg_ts_and_avi() {
    if !have_ffmpeg() {
        eprintln!("ffmpeg not installed; skipping");
        return;
    }
    let hevc = have_encoder("libx265");
    if !hevc {
        eprintln!("ffmpeg has no libx265; skipping the HEVC files");
    }
    let data = tempfile::tempdir().unwrap();
    let media = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let folder = |name: &str, extension: &str| {
        let dir = media.path().join(format!("{name} (2020)"));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(format!("{name} (2020).{extension}"))
    };
    // An MPEG-TS recording (its timeline starts at 1.4 s) with MPEG audio,
    // one whose audio starts late, and AVI files, which store no
    // presentation timestamps: they're made up, so only video without
    // B-frames can be copied.
    let source = scratch.path().join("h264.mkv");
    make_video(&source, "mp2", &[]);
    remux(&source, &folder("Recording", "ts"));
    let late_source = scratch.path().join("late.mkv");
    make_late_video(&late_source);
    remux(&late_source, &folder("Late Recording", "ts"));
    make_video(
        &folder("Old", "avi"),
        "libmp3lame",
        &["-x264-params", "keyint=1000:scenecut=0:bframes=0"],
    );
    make_video(&folder("Reordered", "avi"), "libmp3lame", &[]);
    // Files whose timestamps don't start at zero: the playlist starts at
    // their start time, and converted audio must still start with the video
    // after a seek.
    shift(&source, &folder("Shifted", "mp4"), 5.0);
    shift(&source, &folder("Broadcast Recording", "ts"), 3600.0);
    if hevc {
        make_hevc(&folder("Hevc", "mkv"), "ac3", false);
        make_hevc(&folder("Late Hevc", "mkv"), "aac", true);
        let broadcast = scratch.path().join("broadcast.mkv");
        make_hevc(&broadcast, "ac3", false);
        remux(&broadcast, &folder("Broadcast", "ts"));
    }

    let server = Server::start(data.path(), media.path()).await;
    let out = tempfile::tempdir().unwrap();
    let browser =
        json!({"containers": ["mp4", "webm"], "video_codecs": ["h264"], "audio_codecs": ["aac"]});
    // A TV that plays HEVC from HLS.
    let tv = json!({
        "containers": ["mp4", "webm"],
        "video_codecs": ["h264", "hevc"],
        "audio_codecs": ["aac"],
        "hls_video_codecs": ["h264", "hevc"],
        "hls_audio_codecs": ["aac"],
    });

    // MPEG-TS and AVI: read through for keyframes, then copied.
    for (title, extension) in [
        ("Recording", "ts"),
        ("Old", "avi"),
        ("Shifted", "mp4"),
        ("Broadcast Recording", "ts"),
    ] {
        let started = server.play(server.item(title), &browser, json!({})).await;
        assert_eq!(started["method"], "hls", "{started}");
        assert_eq!(started["copy_video"], true, "{title}: {started}");
        let path = media
            .path()
            .join(format!("{title} (2020)"))
            .join(format!("{title} (2020).{extension}"));
        let lead = video_lead(&path, extension == "avi");
        let session = started["session_id"].as_str().unwrap();
        let playlist = check_copied(&server, session, lead, out.path(), title).await;
        assert!(playlist.contains("0.ts") && !playlist.contains("EXT-X-MAP"));
        assert_eq!(lengths(&playlist).len(), 8, "{title}: {playlist}");
    }

    let reordered = server
        .play(server.item("Reordered"), &browser, json!({}))
        .await;
    assert_eq!(reordered["copy_video"], false, "{reordered}");

    // MPEG-TS whose audio starts 26 seconds in: silence until then, on the
    // file's timeline.
    let late = server
        .play(server.item("Late Recording"), &browser, json!({}))
        .await;
    assert_eq!(late["copy_video"], true, "{late}");
    let session = late["session_id"].as_str().unwrap();
    let hls = format!("{}/api/play/{session}/hls", server.base);
    for (index, silence) in [(2, 26.0 - 20.103), (0, 9.301), (3, 0.0)] {
        let bytes = server
            .get(&format!("{hls}/{index}.ts"))
            .await
            .bytes()
            .await
            .unwrap();
        let path = out.path().join(format!("late-ts{index}.ts"));
        std::fs::write(&path, bytes).unwrap();
        let leading = leading_silence(&path);
        assert!(
            (leading - silence).abs() < 0.15,
            "segment {index} starts with {leading} s of silence, expected {silence}"
        );
    }

    if !hevc {
        return;
    }
    // HEVC goes into fragmented MP4, for clients that take it from HLS.
    let encoded = server.play(server.item("Hevc"), &browser, json!({})).await;
    assert_eq!(encoded["copy_video"], false, "{encoded}");
    for title in ["Hevc", "Broadcast"] {
        let started = server.play(server.item(title), &tv, json!({})).await;
        assert_eq!(started["copy_video"], true, "{title}: {started}");
        let session = started["session_id"].as_str().unwrap();
        let master = server
            .get(&format!(
                "{}{}",
                server.base,
                started["url"].as_str().unwrap()
            ))
            .await
            .text()
            .await
            .unwrap();
        assert!(master.contains("CODECS=\"hvc1.1.6.L"), "{title}: {master}");
        let extension = if title == "Hevc" { "mkv" } else { "ts" };
        let path = media
            .path()
            .join(format!("{title} (2020)"))
            .join(format!("{title} (2020).{extension}"));
        let lead = video_lead(&path, false);
        let playlist = check_copied(&server, session, lead, out.path(), title).await;
        assert!(playlist.contains("#EXT-X-VERSION:7"), "{playlist}");
        let (video, _, _) = probe(&out.path().join(format!("{title}-5.mp4")));
        assert_eq!(video.codec, "hevc");
    }

    // HEVC with audio from 26 seconds: silence first, in fragmented MP4.
    let late = server.play(server.item("Late Hevc"), &tv, json!({})).await;
    assert_eq!(late["copy_video"], true, "{late}");
    assert_eq!(late["copy_audio"], false, "{late}");
    let session = late["session_id"].as_str().unwrap();
    let hls = format!("{}/api/play/{session}/hls", server.base);
    let init = server
        .get(&format!("{hls}/init.mp4"))
        .await
        .bytes()
        .await
        .unwrap();
    for (index, silence) in [(0, 9.301), (1, 10.802), (2, 26.0 - 20.103), (3, 0.0)] {
        let bytes = server
            .get(&format!("{hls}/{index}.m4s"))
            .await
            .bytes()
            .await
            .unwrap();
        let path = out.path().join(format!("late-hevc{index}.mp4"));
        std::fs::write(&path, [&init[..], &bytes[..]].concat()).unwrap();
        let (video, audio, keyframe) = probe(&path);
        let audio = audio.unwrap_or_else(|| panic!("segment {index} has audio"));
        assert!(keyframe && video.codec == "hevc");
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
}

/// Fetches segments `from` to the end in order, as a player does, and
/// gives the copying run time to exit after the last.
async fn fetch_rest(server: &Server, hls: &str, from: usize, count: usize) {
    for index in from..count {
        server.get(&format!("{hls}/{index}.m4s")).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
}

/// A copying run that takes over from an earlier one (stopped for running
/// too far ahead of playback) carries the audio on from the segment before
/// without a gap, converted or copied: LG's TVs stop playing at any gap in
/// the audio. Started at its seek point, the audio left one at every
/// open-GOP keyframe.
#[tokio::test]
async fn carries_audio_on_across_runs() {
    if !have_ffmpeg() || !have_encoder("libx265") {
        eprintln!("ffmpeg or libx265 not installed; skipping");
        return;
    }
    let data = tempfile::tempdir().unwrap();
    let media = tempfile::tempdir().unwrap();
    let folder = |name: &str| {
        let dir = media.path().join(format!("{name} (2020)"));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(format!("{name} (2020).mkv"))
    };
    make_open_gop_hevc(&folder("Converted"), "ac3");
    make_open_gop_hevc(&folder("Copied"), "aac");
    let server = Server::start(data.path(), media.path()).await;
    let tv = json!({
        "containers": ["mp4", "webm"],
        "video_codecs": ["h264", "hevc"],
        "audio_codecs": ["aac", "ac3"],
        "hls_video_codecs": ["h264", "hevc"],
        "hls_audio_codecs": ["aac"],
    });

    for (title, copy_audio) in [("Converted", false), ("Copied", true)] {
        let started = server.play(server.item(title), &tv, json!({})).await;
        assert_eq!(started["copy_video"], true, "{title}: {started}");
        assert_eq!(started["copy_audio"], copy_audio, "{title}: {started}");
        let session = started["session_id"].as_str().unwrap();
        let hls = format!("{}/api/play/{session}/hls", server.base);
        let playlist = server
            .get(&format!("{hls}/main.m3u8"))
            .await
            .text()
            .await
            .unwrap();
        let count = lengths(&playlist).len();
        let dir = data.path().join("transcodes").join(session);
        server.get(&format!("{hls}/init.mp4")).await;
        fetch_rest(&server, &hls, 0, count).await;
        for seam in [3, 6] {
            // As if the run before had stopped after the segment before.
            for index in seam..count {
                std::fs::remove_file(dir.join(format!("{index}.m4s"))).unwrap();
            }
            server.get(&format!("{hls}/{seam}.m4s")).await;
            let before = dir.join(format!("{}.m4s", seam - 1));
            let after = dir.join(format!("{seam}.m4s"));
            let (start, _) = packet_span(&after, "a:0");
            let (before_start, before_length) = packet_span(&before, "a:0");
            let gap = start - (before_start + before_length);
            // At most one AAC packet of overlap (the encoder's priming).
            assert!(
                (-0.022..=0.0005).contains(&gap),
                "{title}, segment {seam}: the audio goes on {gap:.4} s after the segment before"
            );
            let (start, _) = packet_span(&after, "v:0");
            let (before_start, before_length) = packet_span(&before, "v:0");
            let gap = start - (before_start + before_length);
            assert!(
                gap.abs() < 0.002,
                "{title}, segment {seam}: the video goes on {gap:.4} s after the segment before"
            );
            fetch_rest(&server, &hls, seam + 1, count).await;
        }
    }
}

/// What an Apple TV gets over AirPlay: HLS with the text subtitles listed
/// as WebVTT renditions, mapped onto the segments' timestamps and moved by
/// the track's timing.
#[tokio::test]
async fn lists_subtitles_for_airplay() {
    if !have_ffmpeg() {
        eprintln!("ffmpeg not installed; skipping");
        return;
    }
    let data = tempfile::tempdir().unwrap();
    let media = tempfile::tempdir().unwrap();
    let dir = media.path().join("Subbed (2020)");
    std::fs::create_dir_all(&dir).unwrap();
    make_video(&dir.join("Subbed (2020).mkv"), "aac", &[]);
    std::fs::write(
        dir.join("Subbed (2020).en.srt"),
        "1\n00:00:02,000 --> 00:00:04,000\nHello there\n\n2\n00:00:30,000 --> 00:00:32,500\nStill here\n",
    )
    .unwrap();

    let server = Server::start(data.path(), media.path()).await;
    let base = server.base.clone();
    let id = server.item("Subbed");
    // Safari while AirPlaying a video with text subtitles: HLS only.
    let airplay = json!({
        "containers": [],
        "video_codecs": ["h264"],
        "audio_codecs": ["aac"],
        "hls_video_codecs": ["h264"],
        "hls_audio_codecs": ["aac"],
    });
    let play = server
        .play(id, &airplay, json!({"hls_subtitles": true}))
        .await;
    assert_eq!(play["method"], "hls", "{play}");
    assert_eq!(play["copy_video"], true, "{play}");
    let track = play["subtitles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["format"] == "text")
        .unwrap_or_else(|| panic!("no text track: {play}"))["id"]
        .as_str()
        .unwrap()
        .to_string();
    let session = play["session_id"].as_str().unwrap().to_string();
    let master = server
        .get(&format!("{base}{}", play["url"].as_str().unwrap()))
        .await
        .text()
        .await
        .unwrap();
    let media_line = master
        .lines()
        .find(|l| l.starts_with("#EXT-X-MEDIA:TYPE=SUBTITLES"))
        .unwrap_or_else(|| panic!("no subtitle rendition: {master}"));
    assert!(media_line.contains("LANGUAGE=\"en\""), "{media_line}");
    assert!(
        media_line.contains(&format!("URI=\"../subtitles/{track}.m3u8\"")),
        "{media_line}"
    );
    assert!(master.contains("SUBTITLES=\"subs\""), "{master}");

    let rendition = format!("{base}/api/play/{session}/subtitles/{track}.m3u8");
    let playlist = server.get(&rendition).await.text().await.unwrap();
    assert!(playlist.contains("#EXT-X-ENDLIST"), "{playlist}");
    let segment = playlist
        .lines()
        .find(|l| l.starts_with(&track))
        .unwrap_or_else(|| panic!("{playlist}"))
        .to_string();
    assert_eq!(segment, format!("{track}.vtt?hls=1"));
    let vtt = server
        .get(&format!("{base}/api/play/{session}/subtitles/{segment}"))
        .await
        .text()
        .await
        .unwrap();
    // Copied MPEG-TS segments start 10 s (the copy offset) plus ffmpeg's
    // 1.4 s muxing delay in, counted from the file's start time (a few
    // milliseconds early here, for the AAC encoder's priming).
    let map = |vtt: &str| -> i64 {
        let line = vtt.lines().nth(1).unwrap_or_default();
        let rest = line
            .strip_prefix("X-TIMESTAMP-MAP=MPEGTS:")
            .unwrap_or_else(|| panic!("{vtt}"));
        assert!(rest.ends_with(",LOCAL:00:00:00.000"), "{vtt}");
        rest.split(',').next().unwrap().parse().unwrap()
    };
    let start = map(&vtt);
    assert!((1_017_000..=1_026_000).contains(&start), "{vtt}");
    assert!(vtt.contains("00:02.000 --> 00:04.000"), "{vtt}");

    // A timing set in the player reaches the rendition.
    let response = server
        .http
        .put(format!("{base}/api/items/{id}/subtitles/timing"))
        .bearer_auth(&server.token)
        .json(&json!({"session_id": session, "track": track, "offset": 1.5}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    let playlist = server.get(&rendition).await.text().await.unwrap();
    let segment = playlist
        .lines()
        .find(|l| l.starts_with(&track))
        .unwrap()
        .to_string();
    assert_eq!(segment, format!("{track}.vtt?hls=1&offset=1.5&speed=1"));
    let vtt = server
        .get(&format!("{base}/api/play/{session}/subtitles/{segment}"))
        .await
        .text()
        .await
        .unwrap();
    assert_eq!(map(&vtt), start);
    assert!(vtt.contains("00:00:03.500 --> 00:00:05.500"), "{vtt}");

    // Other players get no renditions.
    let browser = json!({"containers": [], "video_codecs": ["h264"], "audio_codecs": ["aac"], "hls_video_codecs": ["h264"], "hls_audio_codecs": ["aac"]});
    let plain = server.play(id, &browser, json!({})).await;
    let master = server
        .get(&format!("{base}{}", plain["url"].as_str().unwrap()))
        .await
        .text()
        .await
        .unwrap();
    assert!(!master.contains("EXT-X-MEDIA"), "{master}");
    let missing = server
        .http
        .get(format!(
            "{base}/api/play/{}/subtitles/{track}.m3u8",
            plain["session_id"].as_str().unwrap()
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status().as_u16(), 404);
}

/// A 12-second 10-bit HEVC video at `rate` frames per second, marked with
/// the transfer function `transfer` (as ffprobe names it), with AAC sound.
fn make_marked_hevc(path: &Path, transfer: &str, rate: &str) {
    let (primaries, matrix) = match transfer {
        "bt709" => ("bt709", "bt709"),
        _ => ("bt2020", "bt2020nc"),
    };
    let source = format!(
        "testsrc2=size=640x360:rate={rate}:duration=12,format=yuv420p10le,\
         setparams=color_primaries={primaries}:color_trc={transfer}:colorspace={matrix}"
    );
    let args = [
        "-f",
        "lavfi",
        "-i",
        &source,
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=48000:duration=12",
        "-c:v",
        "libx265",
        "-preset",
        "ultrafast",
        "-x265-params",
        "keyint=48:min-keyint=48:scenecut=0:log-level=error",
        "-c:a",
        "aac",
    ];
    ffmpeg(&args, path);
}

/// Apple's players refuse copied HDR10 video unless the master playlist
/// gives its range and frame rate, and HLG when it gives only the range.
#[tokio::test]
async fn labels_the_range_of_copied_video() {
    if !have_ffmpeg() || !have_encoder("libx265") {
        eprintln!("ffmpeg or libx265 not installed; skipping");
        return;
    }
    let data = tempfile::tempdir().unwrap();
    let media = tempfile::tempdir().unwrap();
    let marked = [
        ("Pq", "smpte2084", "25", "25.000", "PQ"),
        ("Hlg", "arib-std-b67", "24000/1001", "23.976", "HLG"),
        ("Sdr", "bt709", "24000/1001", "23.976", "SDR"),
    ];
    for (title, transfer, rate, _, _) in marked {
        let dir = media.path().join(format!("{title} (2020)"));
        std::fs::create_dir_all(&dir).unwrap();
        make_marked_hevc(&dir.join(format!("{title} (2020).mkv")), transfer, rate);
    }
    let server = Server::start(data.path(), media.path()).await;
    let apple = json!({
        "containers": ["mp4"],
        "video_codecs": ["h264", "hevc"],
        "audio_codecs": ["aac"],
        "hls_video_codecs": ["h264", "hevc"],
        "hls_audio_codecs": ["aac"],
    });
    let master = |id: i64| {
        let server = &server;
        let apple = &apple;
        async move {
            let started = server.play(id, apple, json!({})).await;
            assert_eq!(started["copy_video"], true, "{started}");
            let url = format!("{}{}", server.base, started["url"].as_str().unwrap());
            server.get(&url).await.text().await.unwrap()
        }
    };
    for (title, _, _, label, range) in marked {
        let playlist = master(server.item(title)).await;
        assert!(
            playlist.contains(&format!(
                "RESOLUTION=640x360,FRAME-RATE={label},VIDEO-RANGE={range},"
            )),
            "{title}: {playlist}"
        );
    }

    // Files probed before frame rates were recorded are asked at playback
    // (the 23.976 taken when that fails would show here).
    let db = watchip_server::db::connect(&data.path().join("watchip.db"))
        .await
        .unwrap();
    let changed = sqlx::query(
        "UPDATE media_files SET streams = json_remove(streams, '$[0].frame_rate') \
         WHERE streams LIKE '%frame_rate%'",
    )
    .execute(&db)
    .await
    .unwrap();
    assert_eq!(changed.rows_affected(), 3);
    let left: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM media_files WHERE streams LIKE '%frame_rate%'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(left, 0);
    let playlist = master(server.item("Pq")).await;
    assert!(
        playlist.contains("FRAME-RATE=25.000,VIDEO-RANGE=PQ,"),
        "{playlist}"
    );
}
