//! Finding end credits in the picture, for shows whose credits roll over
//! different music in every episode.
//!
//! Credits are mostly names in light letters on black. ffmpeg decodes only
//! the keyframes near the end of the video, scaled down to grey, and each
//! is judged on its own: black, light text on black, or anything else. The
//! credits are the last long enough stretch of black and text frames that
//! ends near the end (logos, a preview or a scene can follow them). Where
//! that stretch starts is then narrowed down by decoding every frame
//! between the two keyframes around it, a few a second.
//! Credits over the show's picture aren't found this way, and neither are
//! ones on another colour; those episodes keep the fixed Up next time.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, bail};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

use super::{background_command, ffmpeg_file_arg};

/// Size frames are looked at in.
const WIDTH: usize = 480;
const HEIGHT: usize = 270;
/// Grey levels (0 to 255) up to this are black. Black is 0 after ffmpeg's
/// conversion to grey; this leaves room for compression noise.
const BLACK_MAX: u8 = 24;
/// Grey levels from this are the light of letters.
const LIGHT_MIN: u8 = 110;
/// A step between neighbouring pixels at least this large is an edge.
const EDGE_STEP: i16 = 60;

/// A frame is black when this share of it is.
const BLACK_SHARE: f64 = 0.98;
/// A frame of credits is at least this much black...
const TEXT_BLACK_SHARE: f64 = 0.75;
/// ... and at least this much light.
const TEXT_LIGHT_SHARE: f64 = 0.001;
/// Letters are thin: a row through a line of text crosses many edges for
/// its light pixels, where a lamp or the moon has two edges per row.
const TEXT_EDGES_PER_LIGHT: f64 = 0.4;
/// Text comes in lines: rows with at least this many edges...
const TEXT_ROW_EDGES: usize = 6;
/// ... hold at least this share of all edges.
const TEXT_ROW_SHARE: f64 = 0.6;

/// The credits end at most this long before the end of the video (studio
/// logos, a preview or a scene after the credits can follow them)...
pub const END_SLACK_SECS: f64 = 120.0;
/// ... and last at least this long.
const MIN_SECS: f64 = 15.0;
/// At least this share of their frames show text (not only black).
const MIN_TEXT_SHARE: f64 = 0.3;
/// A single frame of something else (a logo between the names) doesn't
/// end the credits when the frames around it are this close together.
const MAX_GAP_SECS: f64 = 6.0;
/// Frames a second looked at when narrowing down where the credits start.
const NARROW_FPS: u32 = 4;

/// Longest one ffmpeg run may take; a slow network share can take a while.
const READ_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// What a frame shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Black,
    /// Light text on black.
    Text,
    Other,
}

impl Look {
    fn is_credits(self) -> bool {
        self != Look::Other
    }
}

/// A frame looked at, and where it is in seconds from the start of the file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub time: f64,
    pub look: Look,
}

/// Judges a grey frame of `width` pixels a row.
pub fn look(pixels: &[u8], width: usize) -> Look {
    let total = pixels.len();
    if total == 0 || width == 0 {
        return Look::Other;
    }
    let black = pixels.iter().filter(|&&p| p <= BLACK_MAX).count();
    let black_share = black as f64 / total as f64;
    if black_share >= BLACK_SHARE {
        return Look::Black;
    }
    if black_share < TEXT_BLACK_SHARE {
        return Look::Other;
    }
    let light = pixels.iter().filter(|&&p| p >= LIGHT_MIN).count();
    if (light as f64) < total as f64 * TEXT_LIGHT_SHARE {
        return Look::Other;
    }
    let mut edges = 0;
    let mut in_text_rows = 0;
    for row in pixels.chunks_exact(width) {
        let crossed = row
            .windows(2)
            .filter(|pair| (pair[1] as i16 - pair[0] as i16).abs() >= EDGE_STEP)
            .count();
        edges += crossed;
        if crossed >= TEXT_ROW_EDGES {
            in_text_rows += crossed;
        }
    }
    let text = edges as f64 >= light as f64 * TEXT_EDGES_PER_LIGHT
        && in_text_rows as f64 >= edges as f64 * TEXT_ROW_SHARE;
    match text {
        true => Look::Text,
        false => Look::Other,
    }
}

/// The end credits among frames sampled over the end of a video of
/// `duration` seconds, sorted by time: the index of their first sample,
/// and where they end (the time of the first sample after them, or the
/// end of the video).
pub fn credits_run(samples: &[Sample], duration: f64) -> Option<(usize, f64)> {
    // Stretches of black and text, latest first: a fade to black at the
    // very end, after the logos that follow the credits, is one of its own.
    let mut k = samples.len();
    while k > 0 {
        k -= 1;
        if !samples[k].look.is_credits() {
            continue;
        }
        if samples[k].time < duration - END_SLACK_SECS {
            break;
        }
        let last = k;
        let first = run_start(samples, last);
        let end = samples.get(last + 1).map_or(duration, |s| s.time);
        let run = &samples[first..=last];
        let text = run.iter().filter(|s| s.look == Look::Text).count();
        let long_enough = end - samples[first].time >= MIN_SECS;
        let has_text = text >= 2 && text as f64 >= run.len() as f64 * MIN_TEXT_SHARE;
        if long_enough && has_text {
            return Some((first, end));
        }
        k = first;
    }
    None
}

/// The first sample of the stretch of black and text frames that ends at
/// `last`.
fn run_start(samples: &[Sample], last: usize) -> usize {
    let mut first = last;
    let mut k = last;
    while k > 0 {
        k -= 1;
        if samples[k].look.is_credits() {
            first = k;
            continue;
        }
        // One frame of something else between credits close together.
        let bridged = k > 0
            && samples[k - 1].look.is_credits()
            && samples[k + 1].time - samples[k - 1].time <= MAX_GAP_SECS;
        if !bridged {
            break;
        }
    }
    first
}

/// Finds the end credits in the last `length` seconds of video stream
/// `index` (an ffprobe stream index) of a file of `duration` seconds: where
/// they start and end, in seconds from the start of the file.
pub async fn find(
    ffmpeg: &Path,
    video: &Path,
    index: i64,
    duration: f64,
    length: f64,
) -> anyhow::Result<Option<(f64, f64)>> {
    let from = (duration - length).max(0.0);
    let samples = read(ffmpeg, video, index, from, duration - from, None).await?;
    let Some((first, end)) = credits_run(&samples, duration) else {
        return Ok(None);
    };
    let mut start = samples[first].time;
    // Every frame between the last keyframe before the credits and their
    // first one: the credits start after the last one that isn't credits.
    if let Some(before) = first.checked_sub(1).map(|k| samples[k].time) {
        let close = read(
            ffmpeg,
            video,
            index,
            before,
            start - before + 0.5,
            Some(NARROW_FPS),
        )
        .await?;
        start = close
            .iter()
            .rposition(|s| !s.look.is_credits() && s.time < start)
            .and_then(|k| close.get(k + 1))
            .map_or(start, |s| s.time.min(start));
    }
    // The same for their end, which decides whether Up next starts there:
    // the first frame after their last keyframe that isn't credits.
    let mut end = end;
    let after = samples.iter().position(|s| s.time >= end);
    if let Some(last) = after
        .and_then(|k| k.checked_sub(1))
        .map(|k| samples[k].time)
    {
        let close = read(
            ffmpeg,
            video,
            index,
            last,
            end - last + 0.5,
            Some(NARROW_FPS),
        )
        .await?;
        end = close
            .iter()
            .find(|s| !s.look.is_credits() && s.time > last)
            .map_or(end, |s| s.time.min(end));
    }
    Ok(Some((start, end)))
}

/// Looks at the frames of `length` seconds of a video stream from `from`:
/// only its keyframes, or `fps` frames a second.
async fn read(
    ffmpeg: &Path,
    video: &Path,
    index: i64,
    from: f64,
    length: f64,
    fps: Option<u32>,
) -> anyhow::Result<Vec<Sample>> {
    let mut command = background_command(ffmpeg);
    command
        .args(read_args(video, index, from, length, fps))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().context("running ffmpeg")?;
    let stdout = child.stdout.take().context("no ffmpeg output")?;
    let stderr = child.stderr.take().context("no ffmpeg errors")?;
    // ffmpeg's showinfo filter logs each frame's time as it passes.
    let log = tokio::spawn(async move {
        let mut times = Vec::new();
        let mut errors = Vec::new();
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            match frame_time(&line) {
                Some(time) => times.push(time),
                None if !line.contains("Parsed_showinfo") => errors.push(line),
                None => {}
            }
        }
        (times, errors)
    });
    let look_at = async {
        let mut reader = BufReader::with_capacity(WIDTH * HEIGHT, stdout);
        let mut frame = vec![0u8; WIDTH * HEIGHT];
        let mut looks = Vec::new();
        loop {
            match reader.read_exact(&mut frame).await {
                Ok(_) => looks.push(look(&frame, WIDTH)),
                Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(err) => return Err(err).context("reading ffmpeg output"),
            }
        }
        let status = child.wait().await.context("waiting for ffmpeg")?;
        Ok::<_, anyhow::Error>((looks, status))
    };
    let (looks, status) = tokio::time::timeout(READ_TIMEOUT, look_at)
        .await
        .context("ffmpeg took too long reading the video")??;
    let (times, errors) = log.await.unwrap_or_default();
    if !status.success() {
        let tail: Vec<&str> = errors.iter().rev().take(3).map(String::as_str).collect();
        bail!(
            "ffmpeg failed ({status}): {}",
            tail.into_iter().rev().collect::<Vec<_>>().join(" | ")
        );
    }
    if times.len() != looks.len() {
        // Both come in order from the first frame on, so the frames both
        // have still pair up.
        tracing::debug!(
            "ffmpeg gave {} frames of {} but the times of {}",
            looks.len(),
            video.display(),
            times.len()
        );
    }
    let mut samples: Vec<Sample> = times
        .into_iter()
        .zip(looks)
        .map(|(time, look)| Sample {
            time: from + time,
            look,
        })
        .collect();
    samples.sort_by(|a, b| a.time.total_cmp(&b.time));
    Ok(samples)
}

/// The time showinfo logs for a frame, in seconds from where reading began.
fn frame_time(line: &str) -> Option<f64> {
    if !line.contains("Parsed_showinfo") {
        return None;
    }
    let rest = &line[line.find("pts_time:")? + "pts_time:".len()..];
    rest.split_whitespace().next()?.parse().ok()
}

fn read_args(
    video: &Path,
    index: i64,
    from: f64,
    length: f64,
    fps: Option<u32>,
) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> =
        ["-hide_banner", "-nostdin", "-nostats", "-loglevel", "info"]
            .map(Into::into)
            .to_vec();
    if fps.is_none() {
        args.extend(["-skip_frame".into(), "nokey".into()]);
    }
    if from > 0.0 {
        args.extend(["-ss".into(), format!("{from:.3}").into()]);
    }
    // Read only that long: frames past an output limit would still go
    // through showinfo.
    args.extend(["-t".into(), format!("{length:.3}").into()]);
    args.push("-i".into());
    args.push(ffmpeg_file_arg(video));
    args.extend(["-map".into(), format!("0:{index}").into()]);
    let rate = fps.map(|fps| format!("fps={fps},")).unwrap_or_default();
    let filters = format!("{rate}scale={WIDTH}:{HEIGHT}:flags=area,format=gray,showinfo");
    for arg in [
        "-an",
        "-sn",
        "-dn",
        "-vf",
        &filters,
        "-fps_mode",
        "passthrough",
        "-f",
        "rawvideo",
        "-",
    ] {
        args.push(arg.into());
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 96;
    const H: usize = 54;

    fn frame(fill: u8) -> Vec<u8> {
        vec![fill; W * H]
    }

    /// Lines of "letters": short light strokes with gaps, on black.
    fn credits() -> Vec<u8> {
        let mut pixels = frame(3);
        for line in [12, 20, 28, 36] {
            for row in line..line + 3 {
                for x in (20..76).filter(|x| x % 3 == 0) {
                    pixels[row * W + x] = 230;
                }
            }
        }
        pixels
    }

    #[test]
    fn tells_credits_from_dark_scenes() {
        assert_eq!(look(&frame(0), W), Look::Black);
        assert_eq!(look(&frame(5), W), Look::Black);
        assert_eq!(look(&credits(), W), Look::Text);
        // A bright scene, and a dark one (grain around grey 30).
        assert_eq!(look(&frame(140), W), Look::Other);
        let dark: Vec<u8> = (0..W * H).map(|i| 22 + (i * 7 % 17) as u8).collect();
        assert_eq!(look(&dark, W), Look::Other);
        // A lamp in the dark: a light blob, two edges a row.
        let mut lamp = frame(4);
        for row in 10..30 {
            for x in 30..60 {
                lamp[row * W + x] = 250;
            }
        }
        assert_eq!(look(&lamp, W), Look::Other);
    }

    fn samples(looks: &[(f64, Look)]) -> Vec<Sample> {
        looks
            .iter()
            .map(|&(time, look)| Sample { time, look })
            .collect()
    }

    use Look::{Black, Other, Text};

    #[test]
    fn finds_credits_running_to_the_end() {
        let found = samples(&[
            (1000.0, Other),
            (1004.0, Other),
            (1010.0, Black),
            (1012.0, Text),
            (1020.0, Text),
            (1024.0, Other), // a logo between names
            (1026.0, Text),
            (1036.0, Text),
            (1046.0, Text),
        ]);
        assert_eq!(credits_run(&found, 1050.0), Some((2, 1050.0)));
        // Studio logos after them, then a fade to black.
        let mut logo = found.clone();
        logo.extend(samples(&[
            (1048.0, Other),
            (1056.0, Other),
            (1064.0, Other),
            (1068.0, Black),
            (1069.0, Black),
        ]));
        assert_eq!(credits_run(&logo, 1070.0), Some((2, 1048.0)));
        // A scene after them.
        let mut scene = found.clone();
        scene.extend((0..30).map(|i| Sample {
            time: 1048.0 + 2.0 * i as f64,
            look: Other,
        }));
        assert_eq!(credits_run(&scene, 1110.0), Some((2, 1048.0)));
        // Short credits.
        let short = samples(&[(1000.0, Other), (1030.0, Text), (1040.0, Text)]);
        assert_eq!(credits_run(&short, 1047.0), Some((1, 1047.0)));
    }

    #[test]
    fn leaves_endings_without_credits_alone() {
        // The picture goes on to the end.
        let scene = samples(&[
            (1000.0, Text),
            (1020.0, Text),
            (1030.0, Other),
            (1040.0, Other),
        ]);
        assert_eq!(credits_run(&scene, 1170.0), None);
        // Too short, or only black.
        let short = samples(&[(1000.0, Other), (1038.0, Text), (1042.0, Text)]);
        assert_eq!(credits_run(&short, 1050.0), None);
        let black = samples(&[
            (1000.0, Other),
            (1010.0, Black),
            (1030.0, Black),
            (1045.0, Black),
        ]);
        assert_eq!(credits_run(&black, 1050.0), None);
        // Two frames of something else end the credits.
        let broken = samples(&[
            (1000.0, Text),
            (1005.0, Text),
            (1010.0, Other),
            (1012.0, Other),
            (1015.0, Text),
            (1025.0, Text),
            (1035.0, Text),
        ]);
        assert_eq!(credits_run(&broken, 1040.0), Some((4, 1040.0)));
    }

    #[test]
    fn reads_frame_times_from_showinfo() {
        let line = "[Parsed_showinfo_2 @ 0x55f35ac11e80] n:   3 pts:  12012 pts_time:12.5125 \
                    duration: 1001 fmt:gray";
        assert_eq!(frame_time(line), Some(12.5125));
        assert_eq!(frame_time("[h264 @ 0x1] error while decoding"), None);
    }

    #[test]
    fn decodes_keyframes_or_a_few_frames_a_second() {
        let args = |fps| -> String {
            read_args(Path::new("/m/a.mkv"), 0, 2400.0, 480.0, fps)
                .into_iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(
            args(None),
            "-hide_banner -nostdin -nostats -loglevel info -skip_frame nokey -ss 2400.000 \
             -t 480.000 -i file:/m/a.mkv -map 0:0 -an -sn -dn \
             -vf scale=480:270:flags=area,format=gray,showinfo -fps_mode passthrough \
             -f rawvideo -"
        );
        assert!(args(Some(4)).contains("-vf fps=4,scale=480:270"));
        assert!(!args(Some(4)).contains("nokey"));
    }
}
