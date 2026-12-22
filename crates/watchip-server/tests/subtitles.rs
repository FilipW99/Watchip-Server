//! Subtitles against a real ffmpeg: embedded and external text tracks as
//! WebVTT or ASS, and image subtitles (PGS, VobSub) burned into HLS
//! segments. Skipped when ffmpeg isn't installed.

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

/// Frame size of the test video and of its PGS subtitles.
const WIDTH: u16 = 640;
const HEIGHT: u16 = 360;
/// The white box the PGS subtitles draw: x, y, width, height.
const BOX: (u16, u16, u16, u16) = (240, 297, 160, 45);

fn pgs_segment(out: &mut Vec<u8>, seconds: f64, kind: u8, data: &[u8]) {
    out.extend(b"PG");
    out.extend(((seconds * 90_000.0) as u32).to_be_bytes());
    out.extend(0u32.to_be_bytes());
    out.push(kind);
    out.extend((data.len() as u16).to_be_bytes());
    out.extend(data);
}

/// A PGS (.sup) stream that shows a white box at the bottom of the frame
/// during each interval.
fn pgs(events: &[(f64, f64)]) -> Vec<u8> {
    let (x, y, w, h) = BOX;
    let mut window = vec![1, 0];
    for value in [x, y, w, h] {
        window.extend(value.to_be_bytes());
    }
    let mut out = Vec::new();
    let mut composition: u16 = 0;
    let presentation = |objects: u8, composition: u16| {
        let mut pcs = Vec::new();
        pcs.extend(WIDTH.to_be_bytes());
        pcs.extend(HEIGHT.to_be_bytes());
        pcs.push(0x10);
        pcs.extend(composition.to_be_bytes());
        pcs.extend([if objects > 0 { 0x80 } else { 0 }, 0, 0, objects]);
        if objects > 0 {
            pcs.extend([0, 0, 0, 0]);
            pcs.extend(x.to_be_bytes());
            pcs.extend(y.to_be_bytes());
        }
        pcs
    };
    for &(start, end) in events {
        pgs_segment(&mut out, start, 0x16, &presentation(1, composition));
        composition += 1;
        pgs_segment(&mut out, start, 0x17, &window);
        // Palette entry 1: white (Y, Cr, Cb, alpha).
        pgs_segment(&mut out, start, 0x14, &[0, 0, 1, 235, 128, 128, 255]);
        let line = [0, 0xC0 | (w >> 8) as u8, (w & 0xFF) as u8, 1, 0, 0];
        let rle: Vec<u8> = line
            .iter()
            .copied()
            .cycle()
            .take(line.len() * h as usize)
            .collect();
        let mut ods = vec![0, 0, 0, 0xC0];
        ods.extend(&((rle.len() + 4) as u32).to_be_bytes()[1..]);
        ods.extend(w.to_be_bytes());
        ods.extend(h.to_be_bytes());
        ods.extend(&rle);
        pgs_segment(&mut out, start, 0x15, &ods);
        pgs_segment(&mut out, start, 0x80, &[]);
        pgs_segment(&mut out, end, 0x16, &presentation(0, composition));
        composition += 1;
        pgs_segment(&mut out, end, 0x17, &window);
        pgs_segment(&mut out, end, 0x80, &[]);
    }
    out
}

/// A VobSub pair (index text, pictures) that shows the same white box as
/// `pgs`, with one stream per language. `languages` without intervals are
/// listed in the index but have no pictures, as on many DVDs.
fn vobsub(languages: &[(&str, &[(f64, f64)])]) -> (String, Vec<u8>) {
    let (x, y, w, h) = BOX;
    let mut index = format!(
        "# VobSub index file, v7 (do not modify this line!)\n\
         size: {WIDTH}x{HEIGHT}\n\
         palette: 000000, ffffff, 808080, 000000, 000000, 000000, 000000, 000000, \
         000000, 000000, 000000, 000000, 000000, 000000, 000000, 000000\n\n"
    );
    let mut pictures = Vec::new();
    for (number, (language, events)) in languages.iter().enumerate() {
        index.push_str(&format!("id: {language}, index: {number}\n"));
        for &(start, end) in *events {
            // A subtitle picture: every line one run of `w` pixels of
            // colour 1, the top field's lines then the bottom field's.
            let line = (((w as u32) << 2) | 1) as u16;
            let mut spu: Vec<u8> = vec![0; 4];
            let top = spu.len() as u16;
            for _ in 0..h.div_ceil(2) {
                spu.extend(line.to_be_bytes());
            }
            let bottom = spu.len() as u16;
            for _ in 0..h / 2 {
                spu.extend(line.to_be_bytes());
            }
            let first = spu.len() as u16;
            let (x2, y2) = (x + w - 1, y + h - 1);
            let mut commands = vec![0x03, 0x00, 0x10, 0x04, 0x00, 0xF0, 0x05];
            commands.extend([
                (x >> 4) as u8,
                ((x & 0xF) << 4) as u8 | (x2 >> 8) as u8,
                x2 as u8,
                (y >> 4) as u8,
                ((y & 0xF) << 4) as u8 | (y2 >> 8) as u8,
                y2 as u8,
                0x06,
            ]);
            commands.extend(top.to_be_bytes());
            commands.extend(bottom.to_be_bytes());
            commands.extend([0x01, 0xFF]);
            let second = first + 4 + commands.len() as u16;
            spu.extend(0u16.to_be_bytes());
            spu.extend(second.to_be_bytes());
            spu.extend(commands);
            // Shown for `end - start`, in units of 1024 / 90 kHz.
            spu.extend((((end - start) * 90_000.0 / 1024.0) as u16).to_be_bytes());
            spu.extend(second.to_be_bytes());
            spu.extend([0x02, 0xFF]);
            let size = spu.len() as u16;
            spu[..2].copy_from_slice(&size.to_be_bytes());
            spu[2..4].copy_from_slice(&first.to_be_bytes());

            let offset = pictures.len();
            // MPEG-2 pack header, then a private stream 1 packet with the
            // presentation time and the subtitle stream number.
            pictures.extend([0, 0, 1, 0xBA, 0x44, 0, 4, 0, 4, 1, 0x01, 0x89, 0xC3, 0xF8]);
            let pts = (start * 90_000.0) as u64;
            let mut packet = vec![0x81, 0x80, 5];
            packet.extend([
                0x21 | ((pts >> 29) & 0x0E) as u8,
                (pts >> 22) as u8,
                0x01 | ((pts >> 14) & 0xFE) as u8,
                (pts >> 7) as u8,
                0x01 | ((pts << 1) & 0xFE) as u8,
            ]);
            packet.push(0x20 + number as u8);
            packet.extend(&spu);
            pictures.extend([0, 0, 1, 0xBD]);
            pictures.extend((packet.len() as u16).to_be_bytes());
            pictures.extend(packet);

            let ms = (start * 1000.0) as u64;
            index.push_str(&format!(
                "timestamp: {:02}:{:02}:{:02}:{:03}, filepos: {offset:09x}\n",
                ms / 3_600_000,
                ms / 60_000 % 60,
                ms / 1000 % 60,
                ms % 1000
            ));
        }
        index.push('\n');
    }
    (index, pictures)
}

/// Brightness (0-255) of the subtitle box area `at` seconds into a video.
fn box_brightness(path: &Path, at: f64) -> u8 {
    let (x, y, w, h) = BOX;
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(path)
        // Seek after decoding: seeking the input of a short MPEG-TS segment
        // can skip its only keyframe.
        .args(["-ss", &at.to_string(), "-frames:v", "1", "-vf"])
        .arg(format!(
            "crop={}:{}:{}:{},scale=1:1,format=gray",
            w - 40,
            h - 20,
            x + 20,
            y + 10
        ))
        .args(["-f", "rawvideo", "-"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    output.stdout[0]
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

    async fn text(&self, path: &str) -> String {
        let response = self
            .http
            .get(format!("{}{path}", self.base))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200, "GET {path}");
        assert_eq!(
            response.headers()["content-type"],
            "text/vtt; charset=utf-8"
        );
        response.text().await.unwrap()
    }

    /// A subtitle file: its content type and text.
    async fn subtitle_file(&self, path: &str) -> (String, String) {
        let response = self
            .http
            .get(format!("{}{path}", self.base))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200, "GET {path}");
        let content_type = response.headers()["content-type"]
            .to_str()
            .unwrap()
            .to_string();
        (content_type, response.text().await.unwrap())
    }

    async fn play(&self, item_id: i64, extra: Value) -> Value {
        let mut body = json!({"capabilities": {
            "containers": ["mkv"], "video_codecs": ["h264"], "audio_codecs": ["aac"]
        }});
        for (key, value) in extra.as_object().unwrap() {
            body[key] = value.clone();
        }
        self.send(
            reqwest::Method::POST,
            &format!("/api/items/{item_id}/play"),
            Some(body),
        )
        .await
    }

    async fn segment(&self, play: &Value, index: u32, dir: &Path) -> std::path::PathBuf {
        let session = play["session_id"].as_str().unwrap();
        let response = self
            .http
            .get(format!("{}/api/play/{session}/hls/{index}.ts", self.base))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200, "segment {index}");
        let path = dir.join(format!("{session}-{index}.ts"));
        std::fs::write(&path, response.bytes().await.unwrap()).unwrap();
        path
    }
}

fn track_id(play: &Value, codec: &str, external: bool) -> String {
    play["subtitles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["codec"] == codec && t["external"] == external)
        .unwrap_or_else(|| panic!("no {codec} track in {play}"))["id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// Starts a server with a movie library in `media`, and returns it with the
/// id of the one movie in it once scanned.
async fn serve(data: &Path, media: &Path) -> (Server, i64) {
    let mut config = Config::default();
    config.server.data_dir = Some(data.to_path_buf());
    config.scanner.interval_minutes = 0;
    config.transcode.video_encoder =
        std::env::var("WATCHIP_TEST_ENCODER").unwrap_or_else(|_| "libx264".into());
    config.transcode.x264_preset = "ultrafast".into();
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
            Some(json!({"name": "Movies", "kind": "movies", "paths": [media.to_string_lossy()]})),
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
    (server, item_id)
}

#[tokio::test]
async fn converts_and_burns_in_subtitles() {
    if !have_ffmpeg() {
        eprintln!("ffmpeg not installed; skipping");
        return;
    }
    let data = tempfile::tempdir().unwrap();
    let media = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let movie_dir = media.path().join("Movie (2020)");
    std::fs::create_dir_all(&movie_dir).unwrap();

    // Embedded: English SRT and German PGS. Next to the file: a Swedish SRT
    // in Windows-1252 and a Finnish PGS file.
    let english = work.path().join("english.srt");
    std::fs::write(
        &english,
        "1\n00:00:01,000 --> 00:00:04,000\nHello <i>there</i>\n\n2\n00:00:20,000 --> 00:00:22,000\nLast line\n",
    )
    .unwrap();
    let german = work.path().join("german.sup");
    std::fs::write(&german, pgs(&[(1.0, 5.0)])).unwrap();
    std::fs::write(
        movie_dir.join("Movie (2020).sv.srt"),
        b"1\r\n00:00:02,500 --> 00:00:05,000\r\nV\xE4lkommen till \xD6rebro!\r\n",
    )
    .unwrap();
    std::fs::write(movie_dir.join("Movie (2020).fi.sup"), pgs(&[(13.0, 17.0)])).unwrap();
    let video = movie_dir.join("Movie (2020).mkv");
    let size = format!("{WIDTH}x{HEIGHT}");
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args([
            "-f",
            "lavfi",
            "-i",
            &format!("color=c=black:size={size}:rate=25"),
        ])
        .args(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"])
        .arg("-i")
        .arg(&english)
        .arg("-i")
        .arg(&german)
        .args(["-map", "0:v", "-map", "1:a", "-map", "2:0", "-map", "3:0"])
        .args([
            "-t",
            "24",
            "-copyts",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
        ])
        .args(["-c:a", "aac", "-c:s:0", "srt", "-c:s:1", "copy"])
        .args([
            "-metadata:s:s:0",
            "language=eng",
            "-metadata:s:s:1",
            "language=ger",
        ])
        .arg(&video)
        .status()
        .unwrap();
    assert!(status.success());

    let (server, item_id) = serve(data.path(), media.path()).await;

    // The remembered language picks the Swedish file; text subtitles don't
    // stop direct play.
    let prefs = server
        .send(
            reqwest::Method::PUT,
            "/api/auth/me/preferences",
            Some(json!({"subtitle_language": "sv"})),
        )
        .await;
    assert_eq!(prefs["subtitle_language"], "swe");
    let play = server.play(item_id, json!({})).await;
    assert_eq!(play["method"], "direct", "{play}");
    let tracks = play["subtitles"].as_array().unwrap();
    assert_eq!(tracks.len(), 4, "{play}");
    assert_eq!(tracks[0]["id"], "2");
    assert_eq!(tracks[0]["language"], "eng");
    assert_eq!(tracks[1]["format"], "image");
    assert!(tracks[1]["url"].is_null());
    let swedish = track_id(&play, "subrip", true);
    assert_eq!(play["subtitle"], swedish.as_str());

    let vtt = server
        .text(
            tracks.iter().find(|t| t["id"] == swedish.as_str()).unwrap()["url"]
                .as_str()
                .unwrap(),
        )
        .await;
    assert!(vtt.starts_with("WEBVTT"), "{vtt}");
    assert!(vtt.contains("Välkommen till Örebro!"), "{vtt}");
    assert!(vtt.contains("00:02.500 --> 00:05.000"), "{vtt}");
    let vtt = server.text(tracks[0]["url"].as_str().unwrap()).await;
    assert!(vtt.contains("Hello <i>there</i>"), "{vtt}");
    assert!(vtt.contains("Last line"), "{vtt}");

    // Turning subtitles off sticks too.
    server
        .send(
            reqwest::Method::PUT,
            "/api/auth/me/preferences",
            Some(json!({"subtitle_language": null})),
        )
        .await;
    let play = server.play(item_id, json!({})).await;
    assert!(play["subtitle"].is_null(), "{play}");

    // Embedded PGS: transcoded with the subtitles drawn in.
    let german = track_id(&play, "hdmv_pgs_subtitle", false);
    let play = server.play(item_id, json!({"subtitle": german})).await;
    assert_eq!(play["method"], "hls", "{play}");
    assert_eq!(play["subtitle"], german.as_str());
    let reasons = play["reasons"].to_string();
    assert!(
        reasons.contains("PGS subtitles are burned into the video"),
        "{reasons}"
    );
    let first = server.segment(&play, 0, work.path()).await;
    assert!(box_brightness(&first, 3.0) > 150, "subtitle shown at 3 s");
    let second = server.segment(&play, 1, work.path()).await;
    assert!(box_brightness(&second, 3.0) < 60, "no subtitle at 9 s");

    // A PGS file next to the video, starting mid-file as after a seek.
    let finnish = track_id(&play, "hdmv_pgs_subtitle", true);
    let play = server.play(item_id, json!({"subtitle": finnish})).await;
    assert_eq!(play["method"], "hls", "{play}");
    let third = server.segment(&play, 2, work.path()).await;
    assert!(box_brightness(&third, 3.0) > 150, "subtitle shown at 15 s");
    let first = server.segment(&play, 0, work.path()).await;
    assert!(box_brightness(&first, 3.0) < 60, "no subtitle at 3 s");

    // An explicit "none" wins over the preference.
    let play = server.play(item_id, json!({"subtitle": "none"})).await;
    assert!(play["subtitle"].is_null());
    assert_eq!(play["method"], "direct");
}

#[tokio::test]
async fn serves_ass_and_burns_in_vobsub() {
    if !have_ffmpeg() {
        eprintln!("ffmpeg not installed; skipping");
        return;
    }
    let data = tempfile::tempdir().unwrap();
    let media = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let movie_dir = media.path().join("Film (2021)");
    std::fs::create_dir_all(&movie_dir).unwrap();

    // Embedded: ASS with styles and positioning. Next to the file: an SSA
    // file in Windows-1252 with an embedded font, and a VobSub pair with
    // English, an empty French stream and German.
    let styled = work.path().join("styled.ass");
    std::fs::write(
        &styled,
        "[Script Info]\nScriptType: v4.00+\nPlayResX: 1920\nPlayResY: 1080\n\n\
         [V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, \
         OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, \
         Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: Sign,Georgia,60,&H0000FFFF,&H000000FF,&H00400000,&H00000000,0,-1,0,0,100,100,0,0,\
         1,3,0,8,10,10,10,1\n\n\
         [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
         Dialogue: 1,0:00:02.00,0:00:05.00,Sign,,0,0,0,,{\\pos(400,300)\\frz15}A sign, tilted\n",
    )
    .unwrap();
    std::fs::write(
        movie_dir.join("Film (2021).sv.ssa"),
        b"[Script Info]\r\nScriptType: v4.00\r\n\r\n[V4 Styles]\r\n\
          Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, TertiaryColour, \
          BackColour, Bold, Italic, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, \
          MarginV, AlphaLevel, Encoding\r\n\
          Style: Default,Tahoma,24,16777215,65535,65535,0,-1,0,1,2,1,2,10,10,10,0,0\r\n\r\n\
          [Fonts]\r\nfontname: tahoma.ttf\r\nM3QE!M3QE!\r\n\r\n\
          [Events]\r\nFormat: Marked, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\r\n\
          Dialogue: Marked=0,0:00:01.00,0:00:03.00,Default,,0000,0000,0000,,V\xE4lkommen!\r\n",
    )
    .unwrap();
    let (index, pictures) = vobsub(&[
        // On screen from before the start of segment 2 (12 s) to 17 s.
        ("en", &[(10.0, 17.0)]),
        ("fr", &[]),
        ("de", &[(1.0, 5.0)]),
    ]);
    std::fs::write(movie_dir.join("Film (2021).idx"), index).unwrap();
    std::fs::write(movie_dir.join("Film (2021).sub"), pictures).unwrap();
    let video = movie_dir.join("Film (2021).mkv");
    let size = format!("{WIDTH}x{HEIGHT}");
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args([
            "-f",
            "lavfi",
            "-i",
            &format!("color=c=black:size={size}:rate=25"),
        ])
        .args(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"])
        .arg("-i")
        .arg(&styled)
        .args(["-map", "0:v", "-map", "1:a", "-map", "2:0", "-t", "24"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac"])
        .args(["-c:s", "copy", "-metadata:s:s:0", "language=eng"])
        .arg(&video)
        .status()
        .unwrap();
    assert!(status.success());

    let (server, item_id) = serve(data.path(), media.path()).await;
    let play = server.play(item_id, json!({"subtitle": "none"})).await;
    assert_eq!(play["method"], "direct", "{play}");
    let tracks = play["subtitles"].as_array().unwrap();
    let summary: Vec<String> = tracks
        .iter()
        .map(|t| {
            format!(
                "{} {} {}",
                t["codec"].as_str().unwrap(),
                t["language"].as_str().unwrap_or("-"),
                t["url"]
                    .as_str()
                    .map_or("-", |u| u.rsplit('.').next().unwrap())
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            "ass eng ass",
            "dvd_subtitle eng -",
            "dvd_subtitle ger -",
            "ssa swe ass",
        ],
        "{play}"
    );

    // ASS comes as it is, styles and override tags included.
    let (content_type, ass) = server
        .subtitle_file(tracks[0]["url"].as_str().unwrap())
        .await;
    assert_eq!(content_type, "text/x-ssa; charset=utf-8");
    assert!(ass.contains("PlayResX: 1920"), "{ass}");
    assert!(ass.contains("Style: Sign,Georgia,60,&H0000FFFF"), "{ass}");
    // (The MKV's timestamps start a little late, as AAC's do.)
    assert!(
        ass.contains("Dialogue: 1,0:00:02.0")
            && ass.contains(",Sign,,0,0,0,,{\\pos(400,300)\\frz15}A sign, tilted"),
        "{ass}"
    );
    // WebVTT is still there for clients that can't draw ASS.
    let vtt_url = tracks[0]["url"].as_str().unwrap().replace(".ass", ".vtt");
    let (content_type, vtt) = server.subtitle_file(&vtt_url).await;
    assert_eq!(content_type, "text/vtt; charset=utf-8");
    assert!(vtt.contains("A sign, tilted"), "{vtt}");
    // An SSA file: decoded to UTF-8, without the font.
    let (_, ssa) = server
        .subtitle_file(tracks[3]["url"].as_str().unwrap())
        .await;
    assert!(ssa.contains("[V4 Styles]"), "{ssa}");
    assert!(ssa.contains(",,Välkommen!"), "{ssa}");
    assert!(!ssa.contains("[Fonts]") && !ssa.contains("M3QE"), "{ssa}");
    // Picture subtitles have no text form.
    let image_url = tracks[0]["url"].as_str().unwrap().replace(
        tracks[0]["id"].as_str().unwrap(),
        tracks[1]["id"].as_str().unwrap(),
    );
    let response = server
        .http
        .get(format!("{}{image_url}", server.base))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 404);

    // VobSub, English: burned in, starting mid-file with the picture
    // already on screen.
    let english = tracks[1]["id"].as_str().unwrap().to_string();
    let play = server.play(item_id, json!({"subtitle": english})).await;
    assert_eq!(play["method"], "hls", "{play}");
    let reasons = play["reasons"].to_string();
    assert!(
        reasons.contains("VobSub subtitles are burned into the video"),
        "{reasons}"
    );
    let third = server.segment(&play, 2, work.path()).await;
    assert!(box_brightness(&third, 3.0) > 150, "English shown at 15 s");
    assert!(box_brightness(&third, 5.5) < 60, "English gone at 17.5 s");
    let first = server.segment(&play, 0, work.path()).await;
    assert!(box_brightness(&first, 3.0) < 60, "no English at 3 s");

    // German, the index's third language but ffmpeg's second stream.
    let german = tracks[2]["id"].as_str().unwrap().to_string();
    let play = server.play(item_id, json!({"subtitle": german})).await;
    let first = server.segment(&play, 0, work.path()).await;
    assert!(box_brightness(&first, 3.0) > 150, "German shown at 3 s");
    let third = server.segment(&play, 2, work.path()).await;
    assert!(box_brightness(&third, 3.0) < 60, "no German at 15 s");
}

/// What ffmpeg itself makes of a track, as Watchip did before reading
/// subtitles on its own; `&` is unescaped, which ffmpeg leaves out.
fn ffmpeg_webvtt(video: &Path, stream: i64) -> String {
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(video)
        .args([
            "-map",
            &format!("0:{stream}"),
            "-c:s",
            "webvtt",
            "-f",
            "webvtt",
            "-",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

async fn extract(
    video: &Path,
    wanted: &[(i64, &str)],
    at: Option<f64>,
) -> (
    watchip_server::subtitles::extract::Outcome,
    Vec<String>,
    Option<String>,
) {
    use watchip_server::subtitles::extract::{self, Job, Source, Wanted};
    let wanted: Vec<Wanted> = wanted
        .iter()
        .map(|(stream, codec)| Wanted {
            stream: *stream,
            codec: codec.to_string(),
            language: None,
        })
        .collect();
    let job = Job::new(wanted.iter().map(|w| w.stream).collect());
    let source = Source {
        ffmpeg: "ffmpeg".into(),
        ffprobe: "ffprobe".into(),
        video: video.to_path_buf(),
    };
    let outcome = extract::run(&source, &wanted, at, &job).await.unwrap();
    let tracks: Vec<_> = wanted
        .iter()
        .map(|w| job.track(w.stream).unwrap())
        .collect();
    let ass = tracks.iter().find_map(|t| t.ass());
    let vtt = tracks
        .iter()
        .map(|t| t.webvtt().replace("&amp;", "&"))
        .collect();
    (outcome, vtt, ass)
}

#[tokio::test]
async fn reads_embedded_subtitles_like_ffmpeg() {
    if !have_ffmpeg() {
        eprintln!("ffmpeg not installed; skipping");
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let srt = work.path().join("lines.srt");
    let ass = work.path().join("signs.ass");
    let mut lines = String::new();
    let mut events = String::new();
    for i in 0..60 {
        let start = 1 + i * 2;
        lines.push_str(&format!(
            "{}\n00:{:02}:{:02},250 --> 00:{:02}:{:02},900\nLine {i} <i>in italics</i> & <font color=\"red\">red</font>\n\n",
            i + 1,
            start / 60,
            start % 60,
            (start + 1) / 60,
            (start + 1) % 60
        ));
        events.push_str(&format!(
            "Dialogue: 0,0:{:02}:{:02}.50,0:{:02}:{:02}.00,{},,0,0,0,,{{\\pos(10,10)\\b1}}Sign {i}{{\\b0}}\\Nnext\n",
            start / 60,
            start % 60,
            (start + 1) / 60,
            (start + 1) % 60,
            if i % 2 == 0 { "Default" } else { "Italic" }
        ));
    }
    std::fs::write(&srt, lines).unwrap();
    std::fs::write(
        &ass,
        format!(
            "[Script Info]\nScriptType: v4.00+\n\n[V4+ Styles]\n\
             Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
             Style: Default,Arial,20,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,2,2,10,10,10,1\n\
             Style: Italic,Arial,20,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,-1,0,0,100,100,0,0,1,2,2,2,10,10,10,1\n\n\
             [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n{events}"
        ),
    )
    .unwrap();
    // An MKV, which ffmpeg indexes every subtitle block of, and an MP4,
    // whose subtitles only ffmpeg reads.
    let mkv = work.path().join("movie.mkv");
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", "color=c=black:size=160x90:rate=10"])
        .arg("-i")
        .arg(&srt)
        .arg("-i")
        .arg(&ass)
        .args(["-map", "0:v", "-map", "1:0", "-map", "2:0", "-t", "125"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "20"])
        .args(["-c:s:0", "srt", "-c:s:1", "ass"])
        .arg(&mkv)
        .status()
        .unwrap();
    assert!(status.success());
    let mp4 = work.path().join("movie.mp4");
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(&mkv)
        .args([
            "-map", "0:0", "-map", "0:1", "-c:v", "copy", "-c:s", "mov_text",
        ])
        .arg(&mp4)
        .status()
        .unwrap();
    assert!(status.success());

    let srt_vtt = ffmpeg_webvtt(&mkv, 1);
    let ass_vtt = ffmpeg_webvtt(&mkv, 2);
    assert_eq!(srt_vtt.matches("-->").count(), 60, "{srt_vtt}");
    assert!(ass_vtt.contains("<b>Sign 1</b>"), "{ass_vtt}");

    for at in [None, Some(95.0)] {
        let (outcome, vtt, script) = extract(&mkv, &[(1, "subrip"), (2, "ass")], at).await;
        assert!(outcome.indexed, "read through the index");
        assert_eq!(outcome.streams, vec![1, 2]);
        assert_eq!(vtt[0], srt_vtt, "SRT from {at:?}");
        assert_eq!(vtt[1], ass_vtt, "ASS from {at:?}");
        let script = script.unwrap();
        assert!(script.starts_with("[Script Info]\n"), "{script}");
        assert!(
            script.contains("Dialogue: 0,0:00:03.50,0:00:04.00,Italic,,0,0,0,,{\\pos(10,10)\\b1}Sign 1{\\b0}\\Nnext\n"),
            "{script}"
        );
    }

    // From the start, and from 95 s on and then the start up to there.
    let mp4_vtt = ffmpeg_webvtt(&mp4, 1);
    for at in [None, Some(95.0)] {
        let (outcome, vtt, _) = extract(&mp4, &[(1, "mov_text")], at).await;
        assert!(!outcome.indexed);
        assert_eq!(vtt[0], mp4_vtt, "MP4 from {at:?}");
    }
}
