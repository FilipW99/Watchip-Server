//! Deciding where an episode's intro and end credits are, from the music it
//! shares with other episodes of its show.

use crate::media::fingerprint::{self, Fingerprint, STEP_SECS};

/// The intro is looked for in the first quarter of an episode...
const INTRO_SHARE: f64 = 0.25;
/// ... and at most its first 10 minutes (after a cold open, say).
const INTRO_MAX_SECS: f64 = 600.0;
/// The credits are looked for in the last quarter...
const CREDITS_SHARE: f64 = 0.25;
/// ... and at most the last 8 minutes.
const CREDITS_MAX_SECS: f64 = 480.0;

/// An intro lasts at least this long: a title card of a few seconds isn't
/// worth a Skip button...
pub const INTRO_MIN_SECS: f64 = 15.0;
/// ... and at most this long.
pub const INTRO_MAX_LEN_SECS: f64 = 150.0;
/// Shared music at the end counts as credits from this long.
pub const CREDITS_MIN_SECS: f64 = 15.0;
/// Shared stretches that start this close together, seen from different
/// episodes, are the same one.
const SAME_START_SECS: f64 = 3.0;

/// A stretch of an episode, in seconds from the start of the file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub start: f64,
    pub end: f64,
}

impl Span {
    pub fn len(&self) -> f64 {
        self.end - self.start
    }
}

/// Where in a file of `duration` seconds the intro is looked for, as
/// (start, length).
pub fn intro_region(duration: f64) -> (f64, f64) {
    (0.0, (duration * INTRO_SHARE).min(INTRO_MAX_SECS))
}

/// Where in a file of `duration` seconds the credits are looked for.
pub fn credits_region(duration: f64) -> (f64, f64) {
    let length = (duration * CREDITS_SHARE).min(CREDITS_MAX_SECS);
    (duration - length, length)
}

/// The stretches of `mine` (an episode's fingerprint) that `theirs` (one of
/// another episode) shares, of at least `min_secs`.
pub fn shared_spans(mine: &Fingerprint, theirs: &Fingerprint, min_secs: f64) -> Vec<Span> {
    let min_len = (min_secs / STEP_SECS).ceil() as usize;
    fingerprint::shared(&mine.hashes, &theirs.hashes, min_len)
        .into_iter()
        .map(|s| Span {
            start: mine.time(s.a),
            end: mine.time(s.a + s.len - 1) + STEP_SECS,
        })
        .collect()
}

/// Picks the intro (or the credits) among the stretches an episode shares
/// with the episodes it was compared with, of `min_len` to `max_len`
/// seconds: the one most of them share, then the longest. Its start and end
/// are the middle ones of what each comparison found.
pub fn pick(candidates: &[Span], min_len: f64, max_len: f64) -> Option<Span> {
    let fitting: Vec<Span> = candidates
        .iter()
        .copied()
        .filter(|s| s.len() >= min_len && s.len() <= max_len)
        .collect();
    let groups: Vec<Vec<Span>> = fitting
        .iter()
        .map(|c| {
            fitting
                .iter()
                .copied()
                .filter(|s| (s.start - c.start).abs() <= SAME_START_SECS)
                .collect()
        })
        .collect();
    let best = groups.into_iter().max_by(|a, b| {
        a.len()
            .cmp(&b.len())
            .then(median_span(a).len().total_cmp(&median_span(b).len()))
    })?;
    Some(median_span(&best))
}

fn median_span(spans: &[Span]) -> Span {
    let median = |mut values: Vec<f64>| {
        values.sort_by(f64::total_cmp);
        values[values.len() / 2]
    };
    Span {
        start: median(spans.iter().map(|s| s.start).collect()),
        end: median(spans.iter().map(|s| s.end).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(start: f64, end: f64) -> Span {
        Span { start, end }
    }

    #[test]
    fn looks_at_the_start_and_end() {
        assert_eq!(intro_region(1320.0), (0.0, 330.0));
        assert_eq!(intro_region(3600.0), (0.0, 600.0));
        assert_eq!(credits_region(1320.0), (990.0, 330.0));
        assert_eq!(credits_region(3600.0), (3120.0, 480.0));
    }

    #[test]
    fn picks_what_most_episodes_share() {
        let found = [
            span(62.0, 122.0),
            span(300.0, 330.0), // a song only two episodes play
            span(61.5, 121.0),
            span(62.5, 122.5),
            span(10.0, 14.0), // too short
        ];
        assert_eq!(
            pick(&found, INTRO_MIN_SECS, INTRO_MAX_LEN_SECS),
            Some(span(62.0, 122.0))
        );
        // Equally common: the longest.
        let tie = [span(62.0, 80.0), span(300.0, 340.0)];
        assert_eq!(pick(&tie, 15.0, 150.0), Some(span(300.0, 340.0)));
        assert_eq!(pick(&[span(0.0, 400.0)], 15.0, 150.0), None);
        assert_eq!(pick(&[], 15.0, 150.0), None);
    }
}
