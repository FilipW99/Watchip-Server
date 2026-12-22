//! Shows how a subtitle file lines up with a video's speech, found the way
//! the server syncs subtitles, without running a server:
//!
//! ```text
//! cargo run --release --example sync_check -- VIDEO SUBTITLES [--stream N] [--shift S] [--speed K]
//! ```
//!
//! SUBTITLES is an SRT or WebVTT file. `--stream` picks the audio stream by
//! ffprobe index (the first one otherwise). `--shift` and `--speed` move
//! the subtitles first (a cue at `t` goes to `speed * t + shift`), to see
//! what's found for subtitles that are off by a known amount. ffmpeg and
//! ffprobe are taken from PATH; the speech found is cached in a temporary
//! folder for the next run.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, bail};
use watchip_server::media::speech::{AudioTrack, SpeechCache};
use watchip_server::subtitles::sync::{self, Timing};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let mut files = Vec::new();
    let mut stream = None;
    let mut moved = Timing::UNCHANGED;
    while let Some(arg) = args.next() {
        let mut value = |name: &str| -> anyhow::Result<f64> {
            args.next()
                .and_then(|v| v.parse().ok())
                .with_context(|| format!("{name} needs a number"))
        };
        match arg.as_str() {
            "--stream" => stream = Some(value("--stream")? as i64),
            "--shift" => moved.offset = value("--shift")?,
            "--speed" => moved.speed = value("--speed")?,
            _ => files.push(PathBuf::from(arg)),
        }
    }
    let [video, subtitles] = files.as_slice() else {
        bail!("usage: sync_check VIDEO SUBTITLES [--stream N] [--shift S] [--speed K]");
    };

    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(video)
        .output()
        .context("running ffprobe")?;
    let probe: serde_json::Value = serde_json::from_slice(&probe.stdout)?;
    let duration: f64 = probe["format"]["duration"]
        .as_str()
        .and_then(|d| d.parse().ok())
        .context("the video's length is unknown")?;
    let audio = probe["streams"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["codec_type"] == "audio")
        .find(|s| stream.is_none_or(|n| s["index"].as_i64() == Some(n)))
        .context("no such audio stream")?;
    let audio = AudioTrack {
        index: audio["index"].as_i64().unwrap_or(0),
        channels: audio["channels"].as_i64(),
    };

    let bytes = std::fs::read(subtitles)?;
    let mut text = watchip_server::subtitles::convert::decode_text(&bytes);
    if moved != Timing::UNCHANGED {
        text = sync::retime_vtt(&text, moved);
    }
    let cues = sync::dialogue_cues(&text);

    let cache = Arc::new(SpeechCache::new(
        std::env::temp_dir().join("watchip-sync-check"),
    ));
    let started = Instant::now();
    let speech = cache
        .speech(&PathBuf::from("ffmpeg"), video, &audio, duration)
        .await?;
    let listened = started.elapsed();
    let alignment = sync::align(&speech, &cues);
    println!(
        "{}: {} dialogue cues, audio stream {} ({} channels), {:.0} s of {:.0} s listened to in {:.1} s",
        subtitles.display(),
        cues.len(),
        audio.index,
        audio.channels.unwrap_or(0),
        speech.read_secs(),
        duration,
        listened.as_secs_f64()
    );
    println!(
        "{:?}: offset {:+.3} s, speed {:.5}, prominence {:.2}",
        alignment.outcome, alignment.timing.offset, alignment.timing.speed, alignment.prominence
    );
    Ok(())
}
