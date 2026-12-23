//! Audio fingerprints, for finding the music that the episodes of a show
//! share: the theme of the intro and the music of the end credits.
//!
//! ffmpeg decodes the audio to 5512 Hz mono. Every eighth of a second, the
//! spectrum of the next 0.37 seconds between 300 and 2000 Hz is split into
//! 33 bands, and each of the 32 bits of that frame's hash says whether the
//! difference in energy between two neighbouring bands grew since the frame
//! before (the fingerprint of Haitsma and Kalker, "A Highly Robust Audio
//! Fingerprinting System", 2002). The same music gives nearly the same bits
//! at any volume and after any lossy encoding, so two episodes' fingerprints
//! line up where they play the same audio.

use std::f64::consts::PI;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, bail};
use tokio::io::{AsyncReadExt, BufReader};

use super::{background_command, ffmpeg_file_arg};

/// Samples a second the audio is decoded at.
pub const SAMPLE_RATE: u32 = 5512;
/// Samples in a frame: 0.37 seconds.
const FRAME: usize = 2048;
/// Samples from one frame to the next.
const STEP: usize = 689;
/// Seconds from one frame to the next: an eighth of a second.
pub const STEP_SECS: f64 = STEP as f64 / SAMPLE_RATE as f64;
const BANDS: usize = 33;
const LOW_HZ: f64 = 300.0;
const HIGH_HZ: f64 = 2000.0;
/// Frames quieter than this (root mean square of the samples, about -50
/// dBFS) get no hash: any two silences would match.
const QUIET_RMS: f64 = 100.0;
/// The hash of a frame that has none (silence). Never matches.
pub const QUIET: u32 = 0;

/// Two frames match when their hashes differ in at most this many bits.
const MAX_BIT_ERRORS: u32 = 10;
/// A shared stretch goes on across at most this many frames in a row that
/// don't match (2 seconds): a word spoken over the music, say.
const MAX_GAP: usize = 16;
/// At least this share of a shared stretch's frames match.
const MIN_DENSITY: f64 = 0.5;
/// Offsets between two fingerprints that are looked at more closely.
const CANDIDATE_OFFSETS: usize = 4;

/// Longest one ffmpeg run may take; a slow network share can take a while.
const READ_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// The fingerprint of a stretch of a file's audio.
#[derive(Debug, Clone, PartialEq)]
pub struct Fingerprint {
    /// Where the stretch starts, in seconds from the start of the file.
    pub start: f64,
    /// One hash per frame, `STEP_SECS` apart.
    pub hashes: Vec<u32>,
}

impl Fingerprint {
    /// Where frame `index` starts, in seconds from the start of the file.
    pub fn time(&self, index: usize) -> f64 {
        self.start + index as f64 * STEP_SECS
    }

    /// The fingerprint as bytes, for keeping it on disk.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(8 + self.hashes.len() * 4);
        bytes.extend(self.start.to_le_bytes());
        for hash in &self.hashes {
            bytes.extend(hash.to_le_bytes());
        }
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (start, hashes) = bytes.split_first_chunk::<8>()?;
        let (hashes, rest) = hashes.as_chunks::<4>();
        if !rest.is_empty() {
            return None;
        }
        Some(Self {
            start: f64::from_le_bytes(*start),
            hashes: hashes.iter().map(|h| u32::from_le_bytes(*h)).collect(),
        })
    }
}

/// Turns samples into hashes, a frame at a time.
pub struct Hasher {
    window: Vec<f64>,
    /// FFT bins of each band, as a range.
    bands: Vec<(usize, usize)>,
    fft: Fft,
    /// Samples not yet hashed; holds at most one frame.
    pending: Vec<f64>,
    /// The energy differences of the previous frame, unless it was quiet.
    previous: Option<[f64; BANDS - 1]>,
    hashes: Vec<u32>,
    real: Vec<f64>,
    imaginary: Vec<f64>,
}

impl Default for Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Hasher {
    pub fn new() -> Self {
        let window = (0..FRAME)
            .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / FRAME as f64).cos())
            .collect();
        let bin = |hz: f64| (hz * FRAME as f64 / SAMPLE_RATE as f64).round() as usize;
        let edges: Vec<usize> = (0..=BANDS)
            .map(|b| bin(LOW_HZ * (HIGH_HZ / LOW_HZ).powf(b as f64 / BANDS as f64)))
            .collect();
        let bands = edges
            .windows(2)
            .map(|w| (w[0], w[1].max(w[0] + 1)))
            .collect();
        Self {
            window,
            bands,
            fft: Fft::new(FRAME),
            pending: Vec::with_capacity(FRAME + STEP),
            previous: None,
            hashes: Vec::new(),
            real: vec![0.0; FRAME],
            imaginary: vec![0.0; FRAME],
        }
    }

    pub fn push(&mut self, samples: &[i16]) {
        for &sample in samples {
            self.pending.push(sample as f64);
            if self.pending.len() == FRAME {
                self.frame();
                self.pending.drain(..STEP);
            }
        }
    }

    /// The hashes of every whole frame pushed.
    pub fn finish(self) -> Vec<u32> {
        self.hashes
    }

    fn frame(&mut self) {
        let power: f64 = self.pending.iter().map(|s| s * s).sum::<f64>() / FRAME as f64;
        if power.sqrt() < QUIET_RMS {
            self.previous = None;
            self.hashes.push(QUIET);
            return;
        }
        for (i, sample) in self.pending.iter().enumerate() {
            self.real[i] = sample * self.window[i];
            self.imaginary[i] = 0.0;
        }
        self.fft.run(&mut self.real, &mut self.imaginary);
        let mut energy = [0.0; BANDS];
        for (band, &(low, high)) in energy.iter_mut().zip(&self.bands) {
            *band = (low..high)
                .map(|k| self.real[k] * self.real[k] + self.imaginary[k] * self.imaginary[k])
                .sum();
        }
        let mut differences = [0.0; BANDS - 1];
        for (m, difference) in differences.iter_mut().enumerate() {
            *difference = energy[m] - energy[m + 1];
        }
        let hash = match &self.previous {
            Some(previous) => differences.iter().zip(previous).enumerate().fold(
                0u32,
                |hash, (m, (now, before))| match now - before > 0.0 {
                    true => hash | 1 << m,
                    false => hash,
                },
            ),
            None => QUIET,
        };
        self.previous = Some(differences);
        self.hashes.push(hash);
    }
}

/// An in-place radix-2 fast Fourier transform of one size.
struct Fft {
    size: usize,
    cos: Vec<f64>,
    sin: Vec<f64>,
}

impl Fft {
    fn new(size: usize) -> Self {
        assert!(size.is_power_of_two());
        let angle = |k: usize| -2.0 * PI * k as f64 / size as f64;
        Self {
            size,
            cos: (0..size / 2).map(|k| angle(k).cos()).collect(),
            sin: (0..size / 2).map(|k| angle(k).sin()).collect(),
        }
    }

    fn run(&self, real: &mut [f64], imaginary: &mut [f64]) {
        let n = self.size;
        let bits = n.trailing_zeros();
        for i in 0..n {
            let j = i.reverse_bits() >> (usize::BITS - bits);
            if j > i {
                real.swap(i, j);
                imaginary.swap(i, j);
            }
        }
        let mut length = 2;
        while length <= n {
            let stride = n / length;
            for start in (0..n).step_by(length) {
                for k in 0..length / 2 {
                    let (cos, sin) = (self.cos[k * stride], self.sin[k * stride]);
                    let (a, b) = (start + k, start + k + length / 2);
                    let re = real[b] * cos - imaginary[b] * sin;
                    let im = real[b] * sin + imaginary[b] * cos;
                    real[b] = real[a] - re;
                    imaginary[b] = imaginary[a] - im;
                    real[a] += re;
                    imaginary[a] += im;
                }
            }
            length *= 2;
        }
    }
}

/// A stretch of audio two fingerprints share, in frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shared {
    /// First frame in the first fingerprint.
    pub a: usize,
    /// First frame in the second fingerprint.
    pub b: usize,
    /// Frames.
    pub len: usize,
}

fn matches(a: u32, b: u32) -> bool {
    a != QUIET && b != QUIET && (a ^ b).count_ones() <= MAX_BIT_ERRORS
}

/// The stretches of at least `min_len` frames that two fingerprints share,
/// longest first.
///
/// Every frame of one is compared with every frame of the other, counting
/// matches per offset between them. The offsets with the most matches are
/// then walked along for runs of matching frames.
pub fn shared(a: &[u32], b: &[u32], min_len: usize) -> Vec<Shared> {
    let (n, m) = (a.len(), b.len());
    if n == 0 || m == 0 {
        return Vec::new();
    }
    // counts[j + n - 1 - i]: matches of a[i] with b[j].
    let mut counts = vec![0u32; n + m - 1];
    for (i, &x) in a.iter().enumerate() {
        if x == QUIET {
            continue;
        }
        let row = &mut counts[n - 1 - i..n - 1 - i + m];
        for (count, &y) in row.iter_mut().zip(b) {
            if matches(x, y) {
                *count += 1;
            }
        }
    }

    let min_matches = (min_len as f64 * MIN_DENSITY).ceil() as u32;
    let mut offsets: Vec<usize> = (0..counts.len())
        .filter(|&d| counts[d] >= min_matches)
        .collect();
    offsets.sort_by_key(|&d| std::cmp::Reverse(counts[d]));
    let mut picked: Vec<usize> = Vec::new();
    for d in offsets {
        if picked.len() == CANDIDATE_OFFSETS {
            break;
        }
        // Neighbouring offsets see the same audio, a frame later.
        if picked.iter().all(|&p| p.abs_diff(d) > MAX_GAP) {
            picked.push(d);
        }
    }

    let mut found = Vec::new();
    for d in picked {
        // b[i + shift] lines up with a[i].
        let shift = d as isize - (n as isize - 1);
        let first = (-shift).max(0) as usize;
        let last = (m as isize - shift).min(n as isize) as usize;
        let hit: Vec<bool> = (first..last)
            .map(|i| matches(a[i], b[(i as isize + shift) as usize]))
            .collect();
        for (start, end) in runs(&hit) {
            let len = end + 1 - start;
            let matched = hit[start..=end].iter().filter(|h| **h).count();
            if len >= min_len && matched as f64 >= len as f64 * MIN_DENSITY {
                let a_start = first + start;
                found.push(Shared {
                    a: a_start,
                    b: (a_start as isize + shift) as usize,
                    len,
                });
            }
        }
    }
    found.sort_by_key(|s| std::cmp::Reverse(s.len));
    found
}

/// Runs of matching frames along one offset, as first and last frame.
///
/// A frame is in a run where most frames around it (within half a second)
/// match: unrelated audio matches now and then, but never that densely.
/// Stretches of at least `MIN_PIECE` such frames make a run, across gaps of
/// up to `MAX_GAP` frames (a word spoken over the music), and each run is
/// trimmed to the matches at its ends.
fn runs(hit: &[bool]) -> Vec<(usize, usize)> {
    const HALF: usize = 4;
    const MIN_PIECE: usize = 4;
    let n = hit.len();
    let mut before = vec![0usize; n + 1];
    for (i, &h) in hit.iter().enumerate() {
        before[i + 1] = before[i] + h as usize;
    }
    let dense = |i: usize| {
        let (low, high) = (i.saturating_sub(HALF), (i + HALF + 1).min(n));
        (before[high] - before[low]) * 2 > high - low
    };
    // Stretches of dense frames.
    let mut pieces: Vec<(usize, usize)> = Vec::new();
    let mut start = None;
    for i in 0..=n {
        match (i < n && dense(i), start) {
            (true, None) => start = Some(i),
            (false, Some(first)) => {
                if i - first >= MIN_PIECE {
                    pieces.push((first, i - 1));
                }
                start = None;
            }
            _ => {}
        }
    }
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (first, last) in pieces {
        match runs.last_mut() {
            Some(run) if first - run.1 <= MAX_GAP + 1 => run.1 = last,
            _ => runs.push((first, last)),
        }
    }
    runs.into_iter()
        .filter_map(|(first, last)| {
            let start = (first..=last).find(|&i| hit[i])?;
            let end = (first..=last).rev().find(|&i| hit[i])?;
            (end > start).then_some((start, end))
        })
        .collect()
}

/// Reads the fingerprint of `length` seconds of audio track `index` of
/// `video` (an ffprobe stream index) from `start`, all channels mixed.
pub async fn read(
    ffmpeg: &Path,
    video: &Path,
    index: i64,
    start: f64,
    length: f64,
) -> anyhow::Result<Fingerprint> {
    let mut command = background_command(ffmpeg);
    command
        .args(read_args(video, index, start, length))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().context("running ffmpeg")?;
    let stdout = child.stdout.take().context("no ffmpeg output")?;
    let mut stderr = child.stderr.take().context("no ffmpeg errors")?;
    let errors = tokio::spawn(async move {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text).await;
        text
    });
    let listen = async {
        let mut reader = BufReader::with_capacity(64 * 1024, stdout);
        let mut hasher = Hasher::new();
        let mut bytes = vec![0u8; 8192];
        let mut samples = Vec::with_capacity(4096);
        // A sample split between two reads.
        let mut odd: Option<u8> = None;
        loop {
            let read = reader
                .read(&mut bytes)
                .await
                .context("reading ffmpeg output")?;
            if read == 0 {
                break;
            }
            samples.clear();
            let mut data = &bytes[..read];
            if let Some(low) = odd.take() {
                samples.push(i16::from_le_bytes([low, data[0]]));
                data = &data[1..];
            }
            let (pairs, rest) = data.as_chunks::<2>();
            samples.extend(pairs.iter().map(|pair| i16::from_le_bytes(*pair)));
            odd = rest.first().copied();
            hasher.push(&samples);
        }
        let status = child.wait().await.context("waiting for ffmpeg")?;
        Ok::<_, anyhow::Error>((hasher.finish(), status))
    };
    let (hashes, status) = tokio::time::timeout(READ_TIMEOUT, listen)
        .await
        .context("ffmpeg took too long reading the audio")??;
    if !status.success() {
        let text = errors.await.unwrap_or_default();
        let tail: Vec<&str> = text.lines().rev().take(3).collect();
        bail!(
            "ffmpeg failed ({status}): {}",
            tail.into_iter().rev().collect::<Vec<_>>().join(" | ")
        );
    }
    Ok(Fingerprint { start, hashes })
}

fn read_args(video: &Path, index: i64, start: f64, length: f64) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = ["-hide_banner", "-nostdin", "-loglevel", "error"]
        .map(Into::into)
        .to_vec();
    if start > 0.0 {
        args.extend(["-ss".into(), format!("{start:.3}").into()]);
    }
    args.push("-i".into());
    args.push(ffmpeg_file_arg(video));
    args.extend(["-t".into(), format!("{length:.3}").into()]);
    args.extend(["-map".into(), format!("0:{index}").into()]);
    for arg in [
        "-vn",
        "-sn",
        "-dn",
        "-ac",
        "1",
        "-ar",
        &SAMPLE_RATE.to_string(),
        "-f",
        "s16le",
        "-",
    ] {
        args.push(arg.into());
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up piece of music: notes of a few partials, changing every
    /// quarter of a second, picked by `seed`.
    pub(crate) fn music(seed: u64, secs: f64) -> Vec<i16> {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let samples = (secs * SAMPLE_RATE as f64) as usize;
        let note = SAMPLE_RATE as usize / 4;
        let mut out = Vec::with_capacity(samples);
        let mut freqs = [0.0; 3];
        for i in 0..samples {
            if i % note == 0 {
                for f in &mut freqs {
                    *f = 300.0 + (next() % 1500) as f64;
                }
            }
            let t = i as f64 / SAMPLE_RATE as f64;
            let value: f64 = freqs.iter().map(|f| (2.0 * PI * f * t).sin()).sum();
            out.push((value * 6000.0) as i16);
        }
        out
    }

    fn hashes(samples: &[i16]) -> Vec<u32> {
        let mut hasher = Hasher::new();
        hasher.push(samples);
        hasher.finish()
    }

    #[test]
    fn transforms_like_a_dft() {
        let n = 16;
        let fft = Fft::new(n);
        let input: Vec<f64> = (0..n).map(|i| ((i * 7) % 5) as f64 - 2.0).collect();
        let (mut re, mut im) = (input.clone(), vec![0.0; n]);
        fft.run(&mut re, &mut im);
        for k in 0..n {
            let (mut r, mut i) = (0.0, 0.0);
            for (t, x) in input.iter().enumerate() {
                let angle = -2.0 * PI * (k * t) as f64 / n as f64;
                r += x * angle.cos();
                i += x * angle.sin();
            }
            assert!(
                (re[k] - r).abs() < 1e-9 && (im[k] - i).abs() < 1e-9,
                "bin {k}"
            );
        }
    }

    #[test]
    fn silence_has_no_hashes() {
        let quiet = hashes(&vec![0i16; SAMPLE_RATE as usize * 2]);
        assert!(!quiet.is_empty());
        assert!(quiet.iter().all(|&h| h == QUIET));
        assert!(shared(&quiet, &quiet, 4).is_empty());
    }

    #[test]
    fn finds_the_music_two_recordings_share() {
        // Each "episode": its own audio, the same 40 seconds of theme at a
        // different place and volume, then more of its own.
        let theme = music(1, 40.0);
        let episode = |own: u64, before: f64, volume: f64| {
            let mut samples = music(own, before);
            samples.extend(theme.iter().map(|s| (*s as f64 * volume) as i16));
            samples.extend(music(own + 100, 30.0));
            samples
        };
        let a = hashes(&episode(2, 12.0, 1.0));
        let b = hashes(&episode(3, 47.3, 0.4));
        let found = shared(&a, &b, (15.0 / STEP_SECS) as usize);
        assert_eq!(found.len(), 1, "{found:?}");
        let s = found[0];
        let a_start = s.a as f64 * STEP_SECS;
        let b_start = s.b as f64 * STEP_SECS;
        let len = s.len as f64 * STEP_SECS;
        assert!((a_start - 12.0).abs() < 0.5, "starts at {a_start} in a");
        assert!((b_start - 47.3).abs() < 0.5, "starts at {b_start} in b");
        assert!((len - 40.0).abs() < 1.0, "lasts {len}");
    }

    #[test]
    fn different_music_shares_nothing() {
        let a = hashes(&music(5, 120.0));
        let b = hashes(&music(6, 120.0));
        assert_eq!(shared(&a, &b, (15.0 / STEP_SECS) as usize), vec![]);
    }

    #[test]
    fn keeps_fingerprints_as_bytes() {
        let fingerprint = Fingerprint {
            start: 1234.5,
            hashes: vec![0, 1, u32::MAX, 0xDEAD_BEEF],
        };
        let back = Fingerprint::from_bytes(&fingerprint.to_bytes()).unwrap();
        assert_eq!(back, fingerprint);
        assert_eq!(Fingerprint::from_bytes(&[1, 2, 3]), None);
        assert!((fingerprint.time(8) - 1235.5).abs() < 1e-3);
    }

    #[test]
    fn reads_one_track_mixed_to_mono() {
        let args: Vec<String> = read_args(Path::new("/m/a.mkv"), 1, 300.0, 480.0)
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args.join(" "),
            "-hide_banner -nostdin -loglevel error -ss 300.000 -i file:/m/a.mkv -t 480.000 \
             -map 0:1 -vn -sn -dn -ac 1 -ar 5512 -f s16le -"
        );
    }
}
