//! Tries intro and credits detection on samples cut from real episodes,
//! for tuning it without the whole files:
//!
//! ```text
//! cargo run --release --example markers_samples -- SAMPLES_DIR [--verbose]
//! ```
//!
//! SAMPLES_DIR holds a folder per show with, per episode `SxxEyy`:
//! `SxxEyy.probe.json` (ffprobe -show_format -show_streams -show_chapters
//! of the episode), `SxxEyy.intro.flac` (the audio from the start, as
//! long as `detect::intro_region`), `SxxEyy.credits.flac` (the audio of
//! `detect::credits_region`) and `SxxEyy.credits.mkv` (the picture of that
//! stretch, any size and frame rate). Every method is tried on every
//! episode, and what the server would pick is printed last.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::Context;
use watchip_server::markers::detect::{self, Span};
use watchip_server::media::credits::{self, Look, Sample};
use watchip_server::media::{chapters, fingerprint};

struct Episode {
    name: String,
    dir: PathBuf,
    duration: f64,
    chapters: Vec<chapters::Chapter>,
}

fn show(span: Option<Span>) -> String {
    match span {
        Some(s) => format!("{} to {} ({:.1} s)", clock(s.start), clock(s.end), s.len()),
        None => "-".into(),
    }
}

fn clock(secs: f64) -> String {
    let whole = secs.max(0.0);
    format!("{}:{:04.1}", (whole / 60.0).floor() as u64, whole % 60.0)
}

fn episodes(show_dir: &Path) -> anyhow::Result<Vec<Episode>> {
    let mut names: Vec<String> = std::fs::read_dir(show_dir)?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.strip_suffix(".probe.json").map(str::to_owned)
        })
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let json = std::fs::read(show_dir.join(format!("{name}.probe.json")))?;
            let probe: serde_json::Value = serde_json::from_slice(&json)?;
            let duration = probe["format"]["duration"]
                .as_str()
                .and_then(|d| d.parse().ok())
                .context("no duration")?;
            Ok(Episode {
                chapters: chapters::parse(&json)?,
                dir: show_dir.to_path_buf(),
                name,
                duration,
            })
        })
        .collect()
}

/// Fingerprint of a sample that starts `start` seconds into its episode.
async fn listen(file: &Path, start: f64, length: f64) -> anyhow::Result<fingerprint::Fingerprint> {
    let mut print = fingerprint::read(Path::new("ffmpeg"), file, 0, 0.0, length).await?;
    print.start = start;
    Ok(print)
}

/// Every frame of a picture sample, small and grey, with its time in the
/// episode.
async fn look_at(file: &Path, start: f64) -> anyhow::Result<Vec<Sample>> {
    const WIDTH: usize = 480;
    const HEIGHT: usize = 270;
    const FPS: f64 = 2.0;
    let output = tokio::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-i"])
        .arg(file)
        .args(["-an", "-sn", "-vf"])
        .arg(format!(
            "fps={FPS},scale={WIDTH}:{HEIGHT}:flags=area,format=gray"
        ))
        .args(["-f", "rawvideo", "-"])
        .stderr(Stdio::inherit())
        .output()
        .await?;
    anyhow::ensure!(
        output.status.success(),
        "ffmpeg failed on {}",
        file.display()
    );
    let (frames, _) = output.stdout.as_chunks::<{ WIDTH * HEIGHT }>();
    Ok(frames
        .iter()
        .enumerate()
        .map(|(i, pixels)| Sample {
            time: start + i as f64 / FPS,
            look: credits::look(pixels, WIDTH),
        })
        .collect())
}

/// One character per `secs` seconds: B black, T text, . anything else.
fn strip(samples: &[Sample], secs: f64) -> String {
    let per = ((secs * 2.0).round() as usize).max(1);
    samples
        .chunks(per)
        .map(|chunk| {
            if chunk.iter().any(|s| s.look == Look::Text) {
                'T'
            } else if chunk.iter().all(|s| s.look == Look::Black) {
                'B'
            } else {
                '.'
            }
        })
        .collect()
}

/// The nearest episodes, up to four, as the server picks them.
fn partners(count: usize, index: usize) -> Vec<usize> {
    let mut others: Vec<usize> = (0..count).filter(|&i| i != index).collect();
    others.sort_by_key(|&i| i.abs_diff(index));
    others.truncate(4);
    others
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut verbose = false;
    let mut root = None;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--verbose" => verbose = true,
            _ => root = Some(PathBuf::from(arg)),
        }
    }
    let root = root.context("give the samples folder")?;
    let mut shows: Vec<PathBuf> = std::fs::read_dir(&root)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    shows.sort();

    for show_dir in shows {
        let episodes = episodes(&show_dir)?;
        if episodes.is_empty() {
            continue;
        }
        println!(
            "== {}",
            show_dir.file_name().unwrap_or_default().to_string_lossy()
        );
        let mut prints = Vec::new();
        for e in &episodes {
            let (start, length) = detect::intro_region(e.duration);
            let intro =
                listen(&e.dir.join(format!("{}.intro.flac", e.name)), start, length).await?;
            let (start, length) = detect::credits_region(e.duration);
            let ending = listen(
                &e.dir.join(format!("{}.credits.flac", e.name)),
                start,
                length,
            )
            .await?;
            prints.push((intro, ending));
        }
        for (i, e) in episodes.iter().enumerate() {
            println!("{} ({})", e.name, clock(e.duration));
            let titles: Vec<String> = e
                .chapters
                .iter()
                .map(|c| format!("{} {:?}", clock(c.start), c.title))
                .collect();
            if !titles.is_empty() {
                println!("  chapters: {}", titles.join(", "));
            }
            let (chapter_intro, chapter_credits) = chapters::parts(&e.chapters);
            let span = |p: Option<(f64, f64)>| p.map(|(start, end)| Span { start, end });
            println!(
                "  by chapter: intro {}, credits {}",
                show(span(chapter_intro)),
                show(span(chapter_credits))
            );

            let mut intros = Vec::new();
            let mut endings = Vec::new();
            for j in partners(episodes.len(), i) {
                let found =
                    detect::shared_spans(&prints[i].0, &prints[j].0, detect::INTRO_MIN_SECS);
                let ends =
                    detect::shared_spans(&prints[i].1, &prints[j].1, detect::CREDITS_MIN_SECS);
                if verbose {
                    let other = &episodes[j].name;
                    for s in &found {
                        println!("    start shared with {other}: {}", show(Some(*s)));
                    }
                    for s in &ends {
                        println!("    end shared with {other}: {}", show(Some(*s)));
                    }
                }
                intros.extend(found);
                endings.extend(ends);
            }
            let intro = detect::pick(&intros, detect::INTRO_MIN_SECS, detect::INTRO_MAX_LEN_SECS);
            let ending = detect::pick(&endings, detect::CREDITS_MIN_SECS, f64::INFINITY);
            println!(
                "  by music: intro {}, credits {}",
                show(intro),
                show(ending)
            );

            let (start, _) = detect::credits_region(e.duration);
            let samples = look_at(&e.dir.join(format!("{}.credits.mkv", e.name)), start).await?;
            let picture = credits::credits_start(&samples, e.duration).map(|k| samples[k].time);
            println!(
                "  by picture: credits from {}",
                picture.map(clock).unwrap_or_else(|| "-".into())
            );
            if verbose {
                println!(
                    "    picture from {} (2 s each): {}",
                    clock(start),
                    strip(&samples, 2.0)
                );
            }

            let intro = span(chapter_intro).or(intro);
            let credits = span(chapter_credits)
                .or(ending)
                .or(picture.map(|start| Span {
                    start,
                    end: e.duration,
                }));
            let at_end = credits.is_some_and(|c| e.duration - c.end <= credits::END_SLACK_SECS);
            println!(
                "  picked: intro {}, credits {}{}",
                show(intro),
                show(credits),
                if at_end {
                    " (Up next)"
                } else if credits.is_some() {
                    " (Skip credits)"
                } else {
                    ""
                }
            );
        }
    }
    Ok(())
}
