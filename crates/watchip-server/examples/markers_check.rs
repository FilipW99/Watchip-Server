//! Shows what the server finds as the intro and credits of episodes,
//! without running a server:
//!
//! ```text
//! cargo run --release --example markers_check -- EPISODE EPISODE...
//! ```
//!
//! Each episode is compared with the others (give at least two of a show,
//! in order); the end credits are also looked for in the picture. ffmpeg
//! and ffprobe are taken from PATH. `--verbose` prints every shared
//! stretch each comparison finds.

use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

use anyhow::Context;
use watchip_server::markers::detect::{self, Span};
use watchip_server::media::{chapters, credits, fingerprint};

struct Episode {
    path: PathBuf,
    duration: f64,
    audio: i64,
    video: Option<i64>,
}

fn probe(path: PathBuf) -> anyhow::Result<Episode> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(&path)
        .output()
        .context("running ffprobe")?;
    let probe: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let duration: f64 = probe["format"]["duration"]
        .as_str()
        .and_then(|d| d.parse().ok())
        .context("no duration")?;
    let streams = probe["streams"].as_array().context("no streams")?;
    let index = |kind: &str| {
        streams
            .iter()
            .find(|s| s["codec_type"] == kind && s["disposition"]["attached_pic"] != 1)
            .and_then(|s| s["index"].as_i64())
    };
    Ok(Episode {
        audio: index("audio").context("no audio")?,
        video: index("video"),
        path,
        duration,
    })
}

fn show(span: Option<Span>) -> String {
    match span {
        Some(s) => format!("{:.1} to {:.1} ({:.1} s)", s.start, s.end, s.len()),
        None => "-".into(),
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut verbose = false;
    let mut episodes = Vec::new();
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--verbose" => verbose = true,
            _ => episodes.push(probe(PathBuf::from(arg))?),
        }
    }
    let ffmpeg = PathBuf::from("ffmpeg");
    let ffprobe = PathBuf::from("ffprobe");
    let mut prints = Vec::new();
    for e in &episodes {
        let started = Instant::now();
        let (start, length) = detect::intro_region(e.duration);
        let intro = fingerprint::read(&ffmpeg, &e.path, e.audio, start, length).await?;
        let (start, length) = detect::credits_region(e.duration);
        let credits = fingerprint::read(&ffmpeg, &e.path, e.audio, start, length).await?;
        eprintln!(
            "listened to {} in {:.1?}",
            e.path.display(),
            started.elapsed()
        );
        prints.push((intro, credits));
    }
    for (i, e) in episodes.iter().enumerate() {
        let mut intros = Vec::new();
        let mut endings = Vec::new();
        for (j, other) in episodes.iter().enumerate() {
            if i == j {
                continue;
            }
            let found = detect::shared_spans(&prints[i].0, &prints[j].0, detect::INTRO_MIN_SECS);
            let ends = detect::shared_spans(&prints[i].1, &prints[j].1, detect::CREDITS_MIN_SECS);
            if verbose {
                let name = other.path.file_name().unwrap_or_default().to_string_lossy();
                for s in &found {
                    println!("  shares with {name}: {}", show(Some(*s)));
                }
                for s in &ends {
                    println!("  shares at the end with {name}: {}", show(Some(*s)));
                }
            }
            intros.extend(found);
            endings.extend(ends);
        }
        let intro = detect::pick(&intros, detect::INTRO_MIN_SECS, detect::INTRO_MAX_LEN_SECS);
        let ending = detect::pick(&endings, detect::CREDITS_MIN_SECS, f64::INFINITY);
        let chapters = chapters::read(&ffprobe, &e.path).await.unwrap_or_default();
        let (chapter_intro, chapter_credits) = chapters::parts(&chapters);
        let picture = match (ending, e.video) {
            (None, Some(video)) => {
                let (_, length) = detect::credits_region(e.duration);
                let started = Instant::now();
                let found = credits::find(&ffmpeg, &e.path, video, e.duration, length).await?;
                eprintln!("looked at the picture in {:.1?}", started.elapsed());
                found
            }
            _ => None,
        };
        println!("{} ({:.1} s)", e.path.display(), e.duration);
        println!("  intro:   {}", show(intro));
        println!("  credits: {}", show(ending));
        if let Some((start, end)) = picture {
            println!("  credits in the picture: {start:.1} to {end:.1}");
        }
        if chapter_intro.is_some() || chapter_credits.is_some() {
            let span = |p: Option<(f64, f64)>| p.map(|(start, end)| Span { start, end });
            println!(
                "  chapters: intro {}, credits {}",
                show(span(chapter_intro)),
                show(span(chapter_credits))
            );
        }
    }
    Ok(())
}
