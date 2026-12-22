//! Lining subtitles up with the speech in a video.
//!
//! Subtitles made for another release of a film are often off: the release
//! starts with a different logo (a constant offset), or runs at another
//! frame rate (25 fps PAL against 23.976 fps film), which makes them drift
//! further off as the film goes on. Both are fixed by showing a cue written
//! for time `t` at `speed * t + offset`.
//!
//! The timing is found by sliding the cues over where people speak (see
//! `media::speech`) and keeping the shift and speed at which most of the cues
//! fall on speech and most of the speech has a cue, like ffsubsync does. A
//! subtitle that is already in sync, or whose match isn't clearly better
//! than the rest, is left alone: a wrong guess would spoil good subtitles.

use crate::media::speech::{FRAME_SECS, Speech};

/// Speeds tried: the subtitles' frame rate over the video's, for the frame
/// rates releases come in (23.976, 24 and 25 fps).
const SPEEDS: [f64; 7] = [
    1.0,
    25.0 / 23.976,
    23.976 / 25.0,
    24.0 / 23.976,
    23.976 / 24.0,
    25.0 / 24.0,
    24.0 / 25.0,
];
/// Largest shift looked for, in seconds.
const MAX_OFFSET_SECS: f64 = 150.0;
/// The best match must stand out this much from the best one elsewhere
/// (more than `PEAK_WIDTH_SECS` away): (best - median) / (other - median).
/// Correct matches scored 1.7 to 2 on a short film with loud music and
/// effects (more with more lines), subtitles of something else up to 1.3.
const MIN_PROMINENCE: f64 = 1.5;
/// Subtitles whose own timing scores this close to the best match (as a
/// share of the best's lead over the median) are left alone: they're right
/// or nearly so, and the best is likelier to be noise.
const KEEP_IF_CLOSE: f64 = 0.85;
/// Matches closer together than this are the same peak.
const PEAK_WIDTH_SECS: f64 = 2.0;
/// Subtitles that would move less than this anywhere are left as they are.
const IN_SYNC_SECS: f64 = 0.3;
/// Too few cues heard can't be told from chance.
const MIN_CUES: usize = 20;
/// Cues are counted for at most this long: long ones are usually signs or
/// lyrics, not one line of dialogue.
const MAX_CUE_SECS: f64 = 10.0;

/// How a subtitle track is shown: a cue written for time `t` appears at
/// `speed * t + offset` seconds into the video.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timing {
    pub offset: f64,
    pub speed: f64,
}

impl Timing {
    pub const UNCHANGED: Timing = Timing {
        offset: 0.0,
        speed: 1.0,
    };

    pub fn apply(&self, t: f64) -> f64 {
        self.speed * t + self.offset
    }
}

/// WebVTT with every cue moved by `timing`, for players that show a track
/// as it is (Chromecasts). Cues that would end before the video starts are
/// left out.
pub fn retime_vtt(vtt: &str, timing: Timing) -> String {
    let text = vtt.replace("\r\n", "\n");
    let mut out = String::with_capacity(text.len());
    for block in text.split("\n\n") {
        let mut lines: Vec<String> = Vec::new();
        let mut keep = true;
        for line in block.lines() {
            let Some((start, rest)) = line.split_once("-->") else {
                lines.push(line.to_string());
                continue;
            };
            let rest = rest.trim_start();
            let (end, settings) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            match (parse_time(start), parse_time(end)) {
                (Some(start), Some(end)) => {
                    let (start, end) = (timing.apply(start), timing.apply(end));
                    if end <= 0.0 {
                        keep = false;
                        break;
                    }
                    let mut line = format!("{} --> {}", vtt_time(start), vtt_time(end));
                    if !settings.trim().is_empty() {
                        line.push(' ');
                        line.push_str(settings.trim());
                    }
                    lines.push(line);
                }
                _ => lines.push(line.to_string()),
            }
        }
        if keep && !lines.is_empty() {
            out.push_str(&lines.join("\n"));
            out.push_str("\n\n");
        }
    }
    out
}

fn vtt_time(seconds: f64) -> String {
    let ms = (seconds.max(0.0) * 1000.0).round() as u64;
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// A cue's time on screen, in seconds on the subtitles' own timeline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The subtitles were off; `Alignment::timing` fixes them.
    Synced,
    /// The subtitles already match the speech.
    InSync,
    /// No timing matched clearly; the subtitles are left as they are.
    Unsure,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Alignment {
    pub outcome: Outcome,
    /// The best timing found; unchanged when `Unsure`. `InSync` keeps it
    /// to show how close the subtitles were.
    pub timing: Timing,
    /// How much the best match stands out (see `MIN_PROMINENCE`).
    pub prominence: f64,
}

/// The cues of a WebVTT file that are likely spoken: sound descriptions
/// ("[door slams]"), music ("♪ ... ♪") and empty cues are left out.
pub fn dialogue_cues(vtt: &str) -> Vec<Cue> {
    let text = vtt.replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();
    for block in text.split("\n\n") {
        let mut lines = block.lines().skip_while(|line| !line.contains("-->"));
        let Some(timing) = lines.next() else {
            continue;
        };
        let mut parts = timing.split("-->");
        let start = parts.next().and_then(parse_time);
        let end = parts
            .next()
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(parse_time);
        let (Some(start), Some(end)) = (start, end) else {
            continue;
        };
        if end <= start {
            continue;
        }
        let words: Vec<&str> = lines.collect();
        if !is_dialogue(&words.join("\n")) {
            continue;
        }
        cues.push(Cue {
            start,
            end: end.min(start + MAX_CUE_SECS),
        });
    }
    cues.sort_by(|a, b| a.start.total_cmp(&b.start));
    cues
}

/// Parses a WebVTT or SRT time: `[hh:]mm:ss.ttt` (or `,ttt`).
fn parse_time(text: &str) -> Option<f64> {
    let text = text.trim().replace(',', ".");
    let mut parts: Vec<&str> = text.split(':').collect();
    let seconds: f64 = parts.pop()?.parse().ok()?;
    let minutes: f64 = parts.pop().map_or(Some(0.0), |m| m.parse().ok())?;
    let hours: f64 = parts.pop().map_or(Some(0.0), |h| h.parse().ok())?;
    if !parts.is_empty() || !seconds.is_finite() {
        return None;
    }
    Some(hours * 3600.0 + minutes * 60.0 + seconds)
}

/// Whether a cue's text has words someone says, once tags, music notes and
/// bracketed descriptions are taken out.
fn is_dialogue(text: &str) -> bool {
    let mut spoken = String::new();
    for line in text.lines() {
        let mut depth = 0usize;
        let mut in_tag = false;
        // Lyrics: from a music note to the next, or to the end of the line.
        let mut music = false;
        for c in line.chars() {
            match c {
                '<' => in_tag = true,
                '>' if in_tag => in_tag = false,
                _ if in_tag => {}
                '[' | '(' | '{' | '（' | '【' => depth += 1,
                ']' | ')' | '}' | '）' | '】' => depth = depth.saturating_sub(1),
                '♪' | '♫' | '♬' | '♩' | '#' => music = !music,
                _ if depth == 0 && !music => spoken.push(c),
                _ => {}
            }
        }
    }
    spoken.chars().any(char::is_alphanumeric)
}

/// Finds the timing that lines `cues` up with `speech`.
pub fn align(speech: &Speech, cues: &[Cue]) -> Alignment {
    let unsure = Alignment {
        outcome: Outcome::Unsure,
        timing: Timing::UNCHANGED,
        prominence: 0.0,
    };
    let frames = speech.frames();
    if cues.len() < MIN_CUES || frames.is_empty() {
        return unsure;
    }
    // Speech counts for, silence against, a cue; frames not read are 0.
    let mut prefix = Vec::with_capacity(frames.len() + 1);
    let mut sum = 0.0f64;
    prefix.push(0.0);
    for &score in frames {
        if !score.is_nan() {
            sum += score as f64 - 0.5;
        }
        prefix.push(sum);
    }

    let max_shift = (MAX_OFFSET_SECS / FRAME_SECS).round() as i64;
    let shifts = (2 * max_shift + 1) as usize;
    let last = frames.len() as i64;
    let frame_of = |t: f64| (t / FRAME_SECS).round() as i64;
    let at = |i: i64| prefix[i.clamp(0, last) as usize];

    let mut best: Option<(f64, Timing, Vec<f64>)> = None;
    for speed in SPEEDS {
        let mut scores = vec![0.0f64; shifts];
        for cue in cues {
            let start = frame_of(cue.start * speed) - max_shift;
            let end = frame_of(cue.end * speed) - max_shift;
            for (i, score) in scores.iter_mut().enumerate() {
                *score += at(end + i as i64) - at(start + i as i64);
            }
        }
        let (index, &top) = scores
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .expect("there are shifts");
        let timing = Timing {
            offset: (index as i64 - max_shift) as f64 * FRAME_SECS,
            speed,
        };
        // On a tie, the speed tried first (1, then the common ones) wins.
        if best.as_ref().is_none_or(|(score, ..)| top > *score) {
            best = Some((top, timing, scores));
        }
    }
    let Some((top, timing, scores)) = best else {
        return unsure;
    };

    let mut sorted = scores.clone();
    sorted.sort_by(f64::total_cmp);
    let median = sorted[sorted.len() / 2];
    let peak = ((timing.offset / FRAME_SECS).round() as i64 + max_shift) as usize;
    let width = (PEAK_WIDTH_SECS / FRAME_SECS).round() as usize;
    let other = scores
        .iter()
        .enumerate()
        .filter(|(i, _)| i.abs_diff(peak) > width)
        .map(|(_, s)| *s)
        .fold(f64::NEG_INFINITY, f64::max);
    let prominence = match other > median {
        true => (top - median) / (other - median),
        false => f64::INFINITY,
    };
    if top.is_nan() || median.is_nan() || top <= median || prominence < MIN_PROMINENCE {
        return Alignment {
            prominence,
            ..unsure
        };
    }

    // Leave subtitles alone that match about as well as they are.
    let unchanged = scores_at(&prefix, cues, Timing::UNCHANGED);
    if unchanged - median >= KEEP_IF_CLOSE * (top - median) {
        return Alignment {
            outcome: Outcome::InSync,
            timing,
            prominence,
        };
    }

    // How far the cues would move, at the first and the last.
    let first = cues.iter().map(|c| c.start).fold(f64::INFINITY, f64::min);
    let last = cues.iter().map(|c| c.end).fold(f64::NEG_INFINITY, f64::max);
    let moved = (timing.apply(first) - first)
        .abs()
        .max((timing.apply(last) - last).abs());
    let outcome = match moved < IN_SYNC_SECS {
        true => Outcome::InSync,
        false => Outcome::Synced,
    };
    Alignment {
        outcome,
        timing,
        prominence,
    }
}

/// How well `cues` shown with `timing` fall on speech (see `align`).
fn scores_at(prefix: &[f64], cues: &[Cue], timing: Timing) -> f64 {
    let last = prefix.len() as i64 - 1;
    let at = |t: f64| prefix[((t / FRAME_SECS).round() as i64).clamp(0, last) as usize];
    cues.iter()
        .map(|cue| at(timing.apply(cue.end)) - at(timing.apply(cue.start)))
        .sum()
}

#[cfg(test)]
mod tests_support {
    use super::*;

    /// A made-up film: lines of 1 to 4 seconds with pauses of 0.5 to 6.
    pub fn script(seconds: f64, seed: u64) -> Vec<Cue> {
        let mut state = seed;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as f64 / (1u64 << 31) as f64
        };
        let mut cues = Vec::new();
        let mut t = 5.0;
        while t < seconds - 10.0 {
            let length = 1.0 + 3.0 * next();
            cues.push(Cue {
                start: t,
                end: t + length,
            });
            t += length + 0.5 + 5.5 * next();
        }
        cues
    }

    /// Speech where the cues are, with some noise: the detector misses a
    /// little speech and takes some sounds for voices.
    pub fn speech_for(cues: &[Cue], seconds: f64) -> Speech {
        let mut frames = vec![0.15f32; (seconds / FRAME_SECS) as usize];
        for cue in cues {
            let start = (cue.start / FRAME_SECS) as usize;
            let end = ((cue.end / FRAME_SECS) as usize).min(frames.len());
            for frame in &mut frames[start..end] {
                *frame = 0.85;
            }
        }
        for (i, frame) in frames.iter_mut().enumerate() {
            // Music now and then.
            if (i / 500) % 7 == 3 {
                *frame = 0.7;
            }
        }
        Speech::from_frames(frames)
    }

    pub fn moved(cues: &[Cue], timing: Timing) -> Vec<Cue> {
        // The subtitles' own times, given where the speech really is.
        cues.iter()
            .map(|c| Cue {
                start: (c.start - timing.offset) / timing.speed,
                end: (c.end - timing.offset) / timing.speed,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::*;
    use super::*;

    #[test]
    fn retimes_webvtt() {
        let vtt = "WEBVTT\r\n\r\n1\r\n00:00:01.000 --> 00:00:02.500\r\nGone\r\n\r\n\
                   00:01:00.000 --> 00:01:02.000 line:90%\r\n<i>Kept</i>\r\ntwo lines\r\n";
        let moved = retime_vtt(
            vtt,
            Timing {
                offset: -3.0,
                speed: 25.0 / 24.0,
            },
        );
        assert_eq!(
            moved,
            "WEBVTT\n\n00:00:59.500 --> 00:01:01.583 line:90%\n<i>Kept</i>\ntwo lines\n\n"
        );
    }

    #[test]
    fn finds_an_offset() {
        let truth = script(1800.0, 1);
        let speech = speech_for(&truth, 1800.0);
        for offset in [3.2, -10.0, 45.0, -120.0] {
            let subtitles = moved(&truth, Timing { offset, speed: 1.0 });
            let found = align(&speech, &subtitles);
            assert_eq!(found.outcome, Outcome::Synced, "{offset}: {found:?}");
            assert_eq!(found.timing.speed, 1.0);
            assert!((found.timing.offset - offset).abs() < 0.05, "{found:?}");
        }
    }

    #[test]
    fn finds_a_frame_rate_and_offset() {
        let truth = script(2700.0, 2);
        let speech = speech_for(&truth, 2700.0);
        // Subtitles for a 25 fps release on a 23.976 fps video.
        let timing = Timing {
            offset: 1.5,
            speed: 25.0 / 23.976,
        };
        let found = align(&speech, &moved(&truth, timing));
        assert_eq!(found.outcome, Outcome::Synced, "{found:?}");
        assert_eq!(found.timing.speed, timing.speed);
        assert!((found.timing.offset - 1.5).abs() < 0.05, "{found:?}");
    }

    #[test]
    fn leaves_subtitles_in_sync_alone() {
        let truth = script(1800.0, 3);
        let speech = speech_for(&truth, 1800.0);
        let found = align(&speech, &truth);
        assert_eq!(found.outcome, Outcome::InSync, "{found:?}");
        // A tenth of a second off is in sync too.
        let found = align(
            &speech,
            &moved(
                &truth,
                Timing {
                    offset: 0.1,
                    speed: 1.0,
                },
            ),
        );
        assert_eq!(found.outcome, Outcome::InSync, "{found:?}");
    }

    #[test]
    fn is_unsure_about_subtitles_for_something_else() {
        let speech = speech_for(&script(2700.0, 11), 2700.0);
        let found = align(&speech, &script(2700.0, 111));
        assert_eq!(found.outcome, Outcome::Unsure, "{found:?}");
        // Too few lines to tell.
        let few: Vec<Cue> = script(2700.0, 11).into_iter().take(10).collect();
        assert_eq!(align(&speech, &few).outcome, Outcome::Unsure);
    }

    #[test]
    fn works_on_parts_of_the_audio() {
        let truth = script(3600.0, 6);
        let mut frames = speech_for(&truth, 3600.0).frames().to_vec();
        // Only ten 2-minute stretches were read.
        let windows = crate::media::speech::windows(3600.0);
        for (i, frame) in frames.iter_mut().enumerate() {
            let t = i as f64 * FRAME_SECS;
            if !windows.iter().any(|(s, l)| t >= *s && t < s + l) {
                *frame = f32::NAN;
            }
        }
        let speech = Speech::from_frames(frames);
        let timing = Timing {
            offset: -7.3,
            speed: 23.976 / 25.0,
        };
        let found = align(&speech, &moved(&truth, timing));
        assert_eq!(found.outcome, Outcome::Synced, "{found:?}");
        assert_eq!(found.timing.speed, timing.speed);
        assert!((found.timing.offset + 7.3).abs() < 0.05, "{found:?}");
    }

    #[test]
    fn reads_dialogue_cues() {
        let vtt = "WEBVTT\n\n00:01.000 --> 00:03.500\nHello there.\n\n\
                   1:02:03.250 --> 1:02:05.000 align:start\n<i>Where are you?</i>\n\n\
                   00:10.000 --> 00:12.000\n[DOOR SLAMS]\n\n\
                   00:13.000 --> 00:15.000\n♪ la la la ♪\n\n\
                   00:20.000 --> 00:45.000\nA sign that stays up.\n\n\
                   note\n00:50.000 --> 00:49.000\nbackwards\n\n\
                   00:30.000 --> 00:31.000\n(sighs) Fine.\n";
        let cues = dialogue_cues(vtt);
        assert_eq!(
            cues,
            vec![
                Cue {
                    start: 1.0,
                    end: 3.5
                },
                Cue {
                    start: 20.0,
                    end: 30.0
                },
                Cue {
                    start: 30.0,
                    end: 31.0
                },
                Cue {
                    start: 3723.25,
                    end: 3725.0
                },
            ]
        );
        assert_eq!(parse_time("00:01:02,500"), Some(62.5));
        assert_eq!(parse_time("x"), None);
    }
}
