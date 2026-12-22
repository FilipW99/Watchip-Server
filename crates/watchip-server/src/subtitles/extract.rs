//! Getting a video's embedded text subtitles out of it.
//!
//! MKV files are read through their index: only the subtitle blocks are
//! read, a few thousand small reads even for a 75 GB remux, starting near
//! where the viewer is. Other files, and MKV files whose index doesn't list
//! the subtitle blocks, go through ffmpeg, which has to read the whole file:
//! it starts near where the viewer is too, and what it finds can be shown
//! as it comes.
//!
//! All embedded text tracks of a file are read in the same pass.

use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use tokio::io::AsyncReadExt;

use super::matroska::{self, Item, Layout, StreamReader};
use super::text::{Event, Markup, TrackText};
use crate::media::{background_command, ffmpeg_file_arg, language, probe};

/// Reading starts this long before the viewer's position, so the line
/// being spoken is there too.
const LEAD_SECS: f64 = 30.0;
/// How long a subtitle without a duration shows.
const DEFAULT_DURATION_MS: i64 = 5000;
/// Longest an ffmpeg pass may take. Reading a large remux from a slow
/// network share can take minutes.
const FFMPEG_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// An embedded text track to read.
#[derive(Debug, Clone)]
pub struct Wanted {
    /// ffprobe stream index.
    pub stream: i64,
    /// ffmpeg's codec name.
    pub codec: String,
    /// Normalised language, as the track list has it.
    pub language: Option<String>,
}

/// Where the tools and the video are.
#[derive(Debug, Clone)]
pub struct Source {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub video: PathBuf,
}

/// One pass over a file for some of its tracks, and what it found so far.
pub struct Job {
    streams: Vec<i64>,
    tracks: Mutex<HashMap<i64, TrackText>>,
    finished: tokio::sync::watch::Sender<Option<Result<(), String>>>,
}

impl Job {
    pub fn new(streams: Vec<i64>) -> Arc<Job> {
        Arc::new(Job {
            streams,
            tracks: Mutex::new(HashMap::new()),
            finished: tokio::sync::watch::channel(None).0,
        })
    }

    pub fn has(&self, stream: i64) -> bool {
        self.streams.contains(&stream)
    }

    /// A track's events so far.
    pub fn track(&self, stream: i64) -> Option<TrackText> {
        self.tracks.lock().unwrap().get(&stream).cloned()
    }

    fn start_track(&self, stream: i64, markup: Markup, header: Option<String>) {
        // ffmpeg's second pass lists the tracks again; keep what was found.
        self.tracks
            .lock()
            .unwrap()
            .entry(stream)
            .or_insert_with(|| TrackText::new(markup, header));
    }

    fn push(&self, stream: i64, event: Event) {
        if let Some(track) = self.tracks.lock().unwrap().get_mut(&stream) {
            track.events.push(event);
        }
    }

    /// Forgets everything found, before starting over another way.
    fn reset(&self) {
        self.tracks.lock().unwrap().clear();
    }

    /// The earliest event found in any track, in milliseconds.
    fn earliest(&self) -> Option<i64> {
        let tracks = self.tracks.lock().unwrap();
        tracks
            .values()
            .flat_map(|t| t.events.iter().map(|e| e.start))
            .min()
    }

    pub fn finish(&self, result: Result<(), String>) {
        self.finished.send_replace(Some(result));
    }

    /// Waits up to `timeout` for the job to end; None if it hasn't.
    pub async fn wait(&self, timeout: Duration) -> Option<Result<(), String>> {
        let mut receiver = self.finished.subscribe();
        let ended = tokio::time::timeout(timeout, receiver.wait_for(Option::is_some)).await;
        match ended {
            Ok(Ok(result)) => result.clone(),
            _ => None,
        }
    }
}

/// What [`run`] read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// When several tracks can't be read together, only the first one is.
    pub streams: Vec<i64>,
    /// Read through the file's index rather than with ffmpeg.
    pub indexed: bool,
}

/// Reads the wanted tracks into `job`.
pub async fn run(
    source: &Source,
    wanted: &[Wanted],
    at: Option<f64>,
    job: &Arc<Job>,
) -> Result<Outcome> {
    let started = Instant::now();
    let file = source.video.display();
    let all: Vec<i64> = wanted.iter().map(|w| w.stream).collect();

    let video = source.video.clone();
    let inspected = tokio::task::spawn_blocking(move || inspect(&video)).await?;
    let start = match inspected {
        Ok((layout, start)) => {
            let video = source.video.clone();
            let task_wanted = wanted.to_vec();
            let task_job = job.clone();
            let indexed = tokio::task::spawn_blocking(move || {
                read_index(&video, &layout, start, &task_wanted, at, &task_job)
            })
            .await?;
            match indexed {
                Ok(stats) => {
                    tracing::info!(
                        "read {} subtitle track(s) of {file} through its index in {:.1?}: \
                         {} blocks in {} reads of {} KiB in all",
                        wanted.len(),
                        started.elapsed(),
                        stats.blocks,
                        stats.reads,
                        stats.bytes / 1024
                    );
                    return Ok(Outcome {
                        streams: all,
                        indexed: true,
                    });
                }
                Err(err) => {
                    tracing::info!("reading the subtitles of {file} with ffmpeg: {err:#}");
                    job.reset();
                }
            }
            Some(start)
        }
        Err(_) => None,
    };

    let start_ms = match start {
        Some((units, scale)) => units_to_ms(units, scale),
        None => match probe::start_secs(&source.ffprobe, &source.video).await {
            Ok(secs) => (secs * 1000.0).round() as i64,
            Err(err) => {
                tracing::warn!("finding where {file} starts: {err:#}");
                0
            }
        },
    };
    let read = match with_ffmpeg(source, wanted, at, start_ms, job).await {
        Ok(()) => all,
        // One broken track shouldn't keep the others from working.
        Err(err) if wanted.len() > 1 => {
            tracing::warn!("{err:#}; trying subtitle track {} alone", wanted[0].stream);
            job.reset();
            with_ffmpeg(source, &wanted[..1], at, start_ms, job).await?;
            vec![wanted[0].stream]
        }
        Err(err) => return Err(err),
    };
    tracing::info!(
        "read {} subtitle track(s) of {file} with ffmpeg in {:.1?}",
        read.len(),
        started.elapsed()
    );
    Ok(Outcome {
        streams: read,
        indexed: false,
    })
}

fn units_to_ms(units: i64, scale: u64) -> i64 {
    (units as i128 * scale as i128 / 1_000_000) as i64
}

/// The file's Matroska layout and start time (timestamp units, and
/// nanoseconds per unit); fails for other files.
fn inspect(video: &Path) -> Result<(Layout, (i64, u64))> {
    let file = File::open(video).with_context(|| format!("opening {}", video.display()))?;
    let length = file.metadata()?.len();
    let mut reader = BufReader::with_capacity(16 * 1024, file);
    let layout = Layout::read(&mut reader, length)?;
    let start = layout.start(&mut reader, length)?;
    let scale = layout.scale;
    Ok((layout, (start, scale)))
}

/// What a text track's events are written in, by Matroska codec ID.
fn markup_of(codec_id: &str) -> Markup {
    match codec_id {
        "S_TEXT/ASS" | "S_TEXT/SSA" | "S_ASS" | "S_SSA" => Markup::Ass,
        "S_TEXT/WEBVTT" => Markup::WebVtt,
        _ => Markup::Srt,
    }
}

fn header_of(track: &matroska::Track) -> Option<String> {
    track
        .private
        .as_deref()
        .map(|p| String::from_utf8_lossy(p).into_owned())
}

/// Reads the tracks through the file's Cues. Fails without reading any
/// block when the Cues can't be used for them.
fn read_index(
    video: &Path,
    layout: &Layout,
    (start, scale): (i64, u64),
    wanted: &[Wanted],
    at: Option<f64>,
    job: &Job,
) -> Result<matroska::ReadStats> {
    let streams = matroska::stream_indexes(&layout.tracks);
    let mut tracks = Vec::new();
    for wanted in wanted {
        let track = streams
            .iter()
            .find(|(index, _)| *index == wanted.stream)
            .map(|(_, track)| *track)
            .with_context(|| format!("no track for stream {}", wanted.stream))?;
        let codec = matroska::text_codec(track)
            .with_context(|| format!("track {} isn't a text subtitle track", track.number))?;
        // The stream list came from ffprobe; make sure the tracks line up.
        ensure!(
            codec == wanted.codec,
            "stream {} is {} but track {} is {codec}",
            wanted.stream,
            wanted.codec,
            track.number
        );
        if let (Some(expected), Some(found)) =
            (&wanted.language, language::normalize(&track.language))
        {
            ensure!(
                *expected == found,
                "stream {} is in {expected} but track {} in {found}",
                wanted.stream,
                track.number
            );
        }
        tracks.push((wanted.stream, track));
    }

    let mut file = File::open(video).with_context(|| format!("opening {}", video.display()))?;
    let length = file.metadata()?.len();
    let first_time = at.map_or(0, |at| {
        let units = (at - LEAD_SECS).max(0.0) * 1e9 / scale as f64;
        (units as i64 + start).max(0) as u64
    });
    let numbers: Vec<&matroska::Track> = tracks.iter().map(|(_, track)| *track).collect();
    let mut started = false;
    let stats = matroska::read_indexed(&mut file, length, layout, &numbers, first_time, |block| {
        if !started {
            // Only once the Cues turned out usable.
            for (stream, track) in &tracks {
                job.start_track(*stream, markup_of(&track.codec_id), header_of(track));
            }
            started = true;
        }
        let Some((stream, _)) = tracks.iter().find(|(_, t)| t.number == block.track) else {
            return;
        };
        let begin = units_to_ms(block.time as i64 - start, scale);
        let length = block
            .duration
            .map_or(DEFAULT_DURATION_MS, |d| units_to_ms(d as i64, scale));
        job.push(
            *stream,
            Event {
                start: begin,
                end: begin + length,
                text: String::from_utf8_lossy(&block.data).into_owned(),
            },
        );
    })?;
    // Tracks without any blocks at all.
    for (stream, track) in &tracks {
        job.start_track(*stream, markup_of(&track.codec_id), header_of(track));
    }
    Ok(stats)
}

/// Reads the tracks with ffmpeg: from shortly before `at` to the end, then
/// from the start up to where the first pass found its first subtitle.
async fn with_ffmpeg(
    source: &Source,
    wanted: &[Wanted],
    at: Option<f64>,
    start_ms: i64,
    job: &Job,
) -> Result<()> {
    let seek = at
        .filter(|&at| at > 2.0 * LEAD_SECS)
        .map(|at| at - LEAD_SECS);
    ffmpeg_pass(source, wanted, seek, None, start_ms, job).await?;
    if seek.is_some() {
        // ffmpeg writes packets in time order, so once it gets there, the
        // rest was found by the first pass.
        let stop = job.earliest();
        ffmpeg_pass(source, wanted, None, stop, start_ms, job).await?;
    }
    Ok(())
}

/// One ffmpeg run, writing the wanted tracks to a pipe as Matroska.
async fn ffmpeg_pass(
    source: &Source,
    wanted: &[Wanted],
    seek: Option<f64>,
    stop_ms: Option<i64>,
    start_ms: i64,
    job: &Job,
) -> Result<()> {
    let mut command = background_command(&source.ffmpeg);
    // -copyts keeps the file's own times; the start is subtracted below,
    // as ffmpeg does without -copyts.
    command.args(["-hide_banner", "-nostdin", "-loglevel", "error", "-copyts"]);
    if let Some(seek) = seek {
        command.args(["-ss", &format!("{seek:.3}")]);
    }
    command.arg("-i").arg(ffmpeg_file_arg(&source.video));
    for (n, track) in wanted.iter().enumerate() {
        // Matroska holds SRT and ASS as they are; the rest becomes SRT.
        let codec = match track.codec.as_str() {
            "subrip" | "ass" | "ssa" => "copy",
            _ => "srt",
        };
        command
            .args(["-map", &format!("0:{}", track.stream)])
            .args([format!("-c:s:{n}"), codec.to_string()]);
    }
    command
        .args(["-f", "matroska", "-flush_packets", "1", "pipe:1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().context("running ffmpeg")?;
    let stdout = child.stdout.take().context("ffmpeg's output")?;
    let mut stderr = child.stderr.take().context("ffmpeg's errors")?;
    let errors = tokio::spawn(async move {
        let mut text = Vec::new();
        let _ = stderr.read_to_end(&mut text).await;
        String::from_utf8_lossy(&text).into_owned()
    });

    let read = async {
        let mut reader = StreamReader::new(stdout);
        let mut streams: HashMap<u64, i64> = HashMap::new();
        while let Some(item) = reader.next().await? {
            match item {
                Item::Tracks(tracks) => {
                    // Output tracks are in -map order.
                    for (track, wanted) in tracks.iter().zip(wanted) {
                        job.start_track(
                            wanted.stream,
                            markup_of(&track.codec_id),
                            header_of(track),
                        );
                        streams.insert(track.number, wanted.stream);
                    }
                }
                Item::Block {
                    track,
                    time,
                    duration,
                    data,
                } => {
                    let Some(&stream) = streams.get(&track) else {
                        continue;
                    };
                    let start = units_to_ms(time, reader.scale) - start_ms;
                    if stop_ms.is_some_and(|stop| start >= stop) {
                        return anyhow::Ok(true);
                    }
                    let length = duration
                        .map_or(DEFAULT_DURATION_MS, |d| units_to_ms(d as i64, reader.scale));
                    job.push(
                        stream,
                        Event {
                            start,
                            end: start + length,
                            text: String::from_utf8_lossy(&data).into_owned(),
                        },
                    );
                }
            }
        }
        Ok(false)
    };
    let stopped = match tokio::time::timeout(FFMPEG_TIMEOUT, read).await {
        Ok(Ok(stopped)) => stopped,
        Ok(Err(err)) => {
            let _ = child.kill().await;
            let stderr = errors.await.unwrap_or_default();
            return Err(err).context(stderr_tail(&stderr));
        }
        Err(_) => {
            let _ = child.kill().await;
            bail!("ffmpeg took too long");
        }
    };
    if stopped {
        let _ = child.kill().await;
        return Ok(());
    }
    let status = child.wait().await.context("running ffmpeg")?;
    let stderr = errors.await.unwrap_or_default();
    if !status.success() {
        bail!("ffmpeg failed ({status}): {}", stderr_tail(&stderr));
    }
    Ok(())
}

fn stderr_tail(stderr: &str) -> String {
    let tail: Vec<&str> = stderr.lines().rev().take(3).collect();
    tail.into_iter().rev().collect::<Vec<_>>().join(" | ")
}
