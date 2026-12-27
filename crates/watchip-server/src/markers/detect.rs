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

/// An intro lasts at least this long: shorter music, such as a channel's
/// logo, isn't worth a Skip button. Many sitcoms' themes last 9 to 14
/// seconds...
pub const INTRO_MIN_SECS: f64 = 8.0;
/// ... but shorter stretches than this can be other music the episodes
/// share, so they count only when most of the episodes compared agree...
pub const INTRO_SURE_SECS: f64 = 15.0;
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

/// Picks the intro among the stretches an episode shares with each of the
/// episodes it was compared with (one list per episode, empty when it
/// shares nothing). A stretch of `INTRO_SURE_SECS` or more is picked as
/// `pick` does, as before shorter ones counted. Failing that, a shorter one
/// needs most of the episodes, and at least two, to share it.
pub fn pick_intro(found: &[Vec<Span>]) -> Option<Span> {
    let all: Vec<Span> = found.iter().flatten().copied().collect();
    if let Some(sure) = pick(&all, INTRO_SURE_SECS, INTRO_MAX_LEN_SECS) {
        return Some(sure);
    }
    // (episode, stretch) for every short stretch.
    let short: Vec<(usize, Span)> = found
        .iter()
        .enumerate()
        .flat_map(|(episode, spans)| spans.iter().map(move |s| (episode, *s)))
        .filter(|(_, s)| s.len() >= INTRO_MIN_SECS && s.len() < INTRO_SURE_SECS)
        .collect();
    let agreeing = |at: &Span| -> Vec<(usize, Span)> {
        short
            .iter()
            .copied()
            .filter(|(_, s)| (s.start - at.start).abs() <= SAME_START_SECS)
            .collect()
    };
    let episodes = |group: &[(usize, Span)]| {
        let mut which: Vec<usize> = group.iter().map(|(e, _)| *e).collect();
        which.sort_unstable();
        which.dedup();
        which.len()
    };
    let best = short
        .iter()
        .map(|(_, s)| agreeing(s))
        .filter(|group| {
            let agree = episodes(group);
            agree >= 2 && agree * 2 > found.len()
        })
        .max_by(|a, b| {
            let spans = |g: &[(usize, Span)]| g.iter().map(|(_, s)| *s).collect::<Vec<_>>();
            episodes(a).cmp(&episodes(b)).then(
                median_span(&spans(a))
                    .len()
                    .total_cmp(&median_span(&spans(b)).len()),
            )
        })?;
    let spans: Vec<Span> = best.iter().map(|(_, s)| *s).collect();
    Some(median_span(&spans))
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

    #[test]
    fn short_intros_need_most_episodes_to_agree() {
        // An 11-second theme that three of four episodes share.
        let found = vec![
            vec![span(95.0, 106.2)],
            vec![span(95.1, 106.4), span(400.0, 409.0)],
            vec![],
            vec![span(94.9, 106.3)],
        ];
        assert_eq!(pick_intro(&found), Some(span(95.0, 106.3)));
        // Two of four isn't most.
        let found = vec![
            vec![span(95.0, 106.2)],
            vec![span(95.1, 106.4)],
            vec![],
            vec![span(300.0, 309.0)],
        ];
        assert_eq!(pick_intro(&found), None);
        // One episode to compare with isn't enough either.
        assert_eq!(pick_intro(&[vec![span(95.0, 106.2)]]), None);
        // A logo of a few seconds isn't an intro, however common.
        let logo = vec![vec![span(0.0, 5.2)]; 4];
        assert_eq!(pick_intro(&logo), None);
    }

    #[test]
    fn long_intros_are_picked_as_before() {
        // A 40-second theme shared with one episode wins over a short
        // stretch they all share, as it did before short ones counted.
        let found = vec![
            vec![span(60.0, 100.0), span(200.0, 210.0)],
            vec![span(200.2, 210.1)],
            vec![span(199.8, 210.0)],
        ];
        assert_eq!(pick_intro(&found), Some(span(60.0, 100.0)));
        // Short partial matches next to it don't move it.
        let found = vec![
            vec![span(60.0, 100.0)],
            vec![span(60.5, 100.5)],
            vec![span(61.0, 70.0)],
        ];
        assert_eq!(pick_intro(&found), Some(span(60.5, 100.5)));
    }
}
