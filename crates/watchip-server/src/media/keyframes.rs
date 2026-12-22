//! Where a file's video keyframes are, read from the index the container
//! keeps for seeking (Matroska's Cues and the MP4 sample tables) or, for
//! files without one, found by reading the whole file with ffprobe.
//!
//! Copying video into HLS needs segments that start on keyframes, and the
//! playlist lists every segment up front. Reading the index takes a few
//! small reads; reading the whole file takes as long as reading a large
//! movie from disk does, so it's done once and kept (see
//! `playback::keyframes`).

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::process::Stdio;

use anyhow::{Context, Result, bail, ensure};
use tokio::io::{AsyncBufReadExt, BufReader as AsyncBufReader};

use super::{background_command, ffmpeg_file_arg};

/// Whether keyframes of files in `container` can be read from an index.
pub fn has_index(container: &str) -> bool {
    matches!(container, "mkv" | "webm" | "mp4" | "mov")
}

/// The keyframes listed in a file's index.
#[derive(Debug, Clone, PartialEq)]
pub struct Index {
    /// Keyframe times of the file's first video track, in seconds on the
    /// file's own timeline (as ffmpeg reports them), ascending.
    pub times: Vec<f64>,
    /// How much data comes between the keyframes, when the index says.
    pub bytes: Option<Bytes>,
}

/// Where each keyframe is in a file's data, in bytes, so that the data
/// between two keyframes is the difference. In Matroska that is every
/// track's data (the clusters); in MP4, the video's samples only.
#[derive(Debug, Clone, PartialEq)]
pub struct Bytes {
    /// One per keyframe time.
    pub at: Vec<u64>,
    /// Where the last keyframe's stretch ends.
    pub end: u64,
}

/// A keyframe as read from an index: its time and where it is.
type Entry = (f64, Option<u64>);

/// Reads the keyframes of the file's first video track from its index.
pub fn read(path: &Path, container: &str) -> Result<Index> {
    let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let length = file.metadata()?.len();
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let (entries, end) = match container {
        "mkv" | "webm" => matroska::keyframes(&mut reader, length)?,
        "mp4" | "mov" => mp4::keyframes(&mut reader, length)?,
        other => bail!("{other} files have no keyframe index"),
    };
    let index = index(entries, end);
    ensure!(
        !index.times.is_empty(),
        "the index lists no video keyframes"
    );
    Ok(index)
}

/// Sorts the entries by time, and keeps their positions when every entry
/// has one and they grow with time.
fn index(mut entries: Vec<Entry>, end: Option<u64>) -> Index {
    entries.retain(|(t, _)| t.is_finite());
    entries.sort_by(|a, b| a.0.total_cmp(&b.0));
    entries.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-6);
    let at: Option<Vec<u64>> = entries.iter().map(|(_, position)| *position).collect();
    let bytes = at.zip(end).and_then(|(at, end)| {
        let ascending = at.windows(2).all(|w| w[0] <= w[1]);
        let within = at.last().is_none_or(|last| *last <= end);
        (ascending && within).then_some(Bytes { at, end })
    });
    Index {
        times: entries.into_iter().map(|(t, _)| t).collect(),
        bytes,
    }
}

/// Reads `length` bytes at `position`, refusing implausibly large elements.
fn read_at<R: Read + Seek>(reader: &mut R, position: u64, length: u64) -> Result<Vec<u8>> {
    const LIMIT: u64 = 256 * 1024 * 1024;
    ensure!(
        length <= LIMIT,
        "index element of {length} bytes is too large"
    );
    reader.seek(SeekFrom::Start(position))?;
    let mut data = vec![0; length as usize];
    reader
        .read_exact(&mut data)
        .context("the file ends inside its index")?;
    Ok(data)
}

fn uint(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0, |value, &b| (value << 8) | b as u64)
}

/// Keyframes found by reading a whole file.
#[derive(Debug, Clone, PartialEq)]
pub struct Scan {
    /// ffmpeg's start time of the file, in seconds.
    pub start: f64,
    /// Keyframe times of the video stream on the file's timeline, ascending.
    pub times: Vec<f64>,
}

/// Reads a whole file with ffprobe for the keyframes of video stream
/// `stream_index` (ffprobe's index). With `generate_pts`, ffprobe makes up
/// presentation timestamps the file doesn't have (AVI), as ffmpeg does when
/// copying with the same flag. Made-up timestamps follow the order frames
/// are stored in, so such a file is refused when its video has B-frames:
/// copied, its frames would be shown out of order.
pub async fn scan(
    ffprobe: &Path,
    file: &Path,
    stream_index: i64,
    generate_pts: bool,
) -> Result<Scan> {
    let mut command = background_command(ffprobe);
    command.args(["-v", "error"]);
    if generate_pts {
        command.args(["-fflags", "+genpts"]);
    }
    command
        .args(["-select_streams", &stream_index.to_string()])
        .args([
            "-show_entries",
            "packet=pts_time,flags:stream=has_b_frames:format=start_time",
        ])
        .args(["-of", "compact", "-i"])
        .arg(ffmpeg_file_arg(file))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().context("running ffprobe")?;
    let stdout = child.stdout.take().context("ffprobe has no output")?;
    let stderr = child.stderr.take().context("ffprobe has no error output")?;
    // Errors are read alongside, so a chatty file can't fill the pipe.
    let errors = tokio::spawn(async move {
        let mut lines = AsyncBufReader::new(stderr).lines();
        let mut kept = Vec::new();
        while let Ok(Some(line)) = lines.next_line().await {
            if kept.len() < 5 {
                kept.push(line);
            }
        }
        kept.join(" | ")
    });
    let mut parser = ScanParser::default();
    let mut lines = AsyncBufReader::new(stdout).lines();
    while let Some(line) = lines.next_line().await.context("reading ffprobe output")? {
        parser.line(&line);
    }
    let status = child.wait().await.context("running ffprobe")?;
    let errors = errors.await.unwrap_or_default();
    if !status.success() {
        bail!("ffprobe failed ({status}): {errors}");
    }
    let reorders = parser.reorders;
    let scan = parser.finish()?;
    ensure!(
        !(generate_pts && reorders),
        "the video has B-frames and the file stores no presentation times"
    );
    Ok(scan)
}

/// Reads ffprobe's compact output: `packet|pts_time=1.5|flags=K__` lines,
/// then `stream|has_b_frames=2` and `format|start_time=1.4`.
#[derive(Default)]
struct ScanParser {
    start: Option<f64>,
    times: Vec<f64>,
    /// The video has B-frames: frames are stored out of display order.
    reorders: bool,
}

impl ScanParser {
    fn line(&mut self, line: &str) {
        let mut fields = line.split('|');
        let section = fields.next().unwrap_or_default();
        let mut time = None;
        let mut keyframe = false;
        for field in fields {
            let Some((key, value)) = field.split_once('=') else {
                continue;
            };
            match key {
                "pts_time" | "start_time" => {
                    time = value.parse::<f64>().ok().filter(|t| t.is_finite())
                }
                // D: a packet ffmpeg discards.
                "flags" => keyframe = value.starts_with('K') && !value.contains('D'),
                "has_b_frames" => self.reorders |= value.parse::<u32>().is_ok_and(|n| n > 0),
                _ => {}
            }
        }
        match section {
            "packet" if keyframe => self.times.extend(time),
            "format" => self.start = time,
            _ => {}
        }
    }

    fn finish(mut self) -> Result<Scan> {
        self.times.sort_by(f64::total_cmp);
        self.times.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        ensure!(!self.times.is_empty(), "the video has no keyframes");
        let start = self.start.unwrap_or(0.0);
        Ok(Scan {
            start,
            times: self.times,
        })
    }
}

mod matroska {
    use std::collections::HashSet;

    use super::*;

    const EBML: u32 = 0x1A45_DFA3;
    const SEGMENT: u32 = 0x1853_8067;
    const SEEK_HEAD: u32 = 0x114D_9B74;
    const SEEK: u32 = 0x4DBB;
    const SEEK_ID: u32 = 0x53AB;
    const SEEK_POSITION: u32 = 0x53AC;
    const INFO: u32 = 0x1549_A966;
    const TIMESTAMP_SCALE: u32 = 0x2A_D7B1;
    const TRACKS: u32 = 0x1654_AE6B;
    const TRACK_ENTRY: u32 = 0xAE;
    const TRACK_NUMBER: u32 = 0xD7;
    const TRACK_TYPE: u32 = 0x83;
    const TRACK_TYPE_VIDEO: u64 = 1;
    const CUES: u32 = 0x1C53_BB6B;
    const CUE_POINT: u32 = 0xBB;
    const CUE_TIME: u32 = 0xB3;
    const CUE_TRACK_POSITIONS: u32 = 0xB7;
    const CUE_TRACK: u32 = 0xF7;
    const CUE_CLUSTER_POSITION: u32 = 0xF1;
    const CLUSTER: u32 = 0x1F43_B675;

    /// Elements after the first cluster that are stepped over looking for
    /// Cues the SeekHead doesn't mention. Each step is one small read.
    const MAX_SCAN: usize = 200_000;

    struct Header {
        id: u32,
        /// None for "unknown size" (live streams).
        size: Option<u64>,
        data_start: u64,
    }

    /// An element ID, which keeps its length marker: 1 to 4 bytes.
    fn read_id<R: Read>(reader: &mut R) -> Result<(u32, u64)> {
        let mut first = [0u8; 1];
        reader.read_exact(&mut first)?;
        let length = first[0].leading_zeros() as usize + 1;
        ensure!(length <= 4, "invalid element ID");
        let mut rest = [0u8; 3];
        reader.read_exact(&mut rest[..length - 1])?;
        let id = rest[..length - 1]
            .iter()
            .fold(first[0] as u32, |id, &b| (id << 8) | b as u32);
        Ok((id, length as u64))
    }

    /// A data size: 1 to 8 bytes, with the length marker removed.
    fn read_size<R: Read>(reader: &mut R) -> Result<(Option<u64>, u64)> {
        let mut first = [0u8; 1];
        reader.read_exact(&mut first)?;
        let length = first[0].leading_zeros() as usize + 1;
        ensure!(length <= 8, "invalid element size");
        let mut rest = [0u8; 7];
        reader.read_exact(&mut rest[..length - 1])?;
        let marker_mask = if length == 8 { 0 } else { 0xFFu8 >> length };
        let value = rest[..length - 1]
            .iter()
            .fold((first[0] & marker_mask) as u64, |v, &b| (v << 8) | b as u64);
        let unknown = value == (1u64 << (7 * length)) - 1;
        Ok(((!unknown).then_some(value), length as u64))
    }

    fn header<R: Read + Seek>(reader: &mut R, position: u64) -> Result<Header> {
        reader.seek(SeekFrom::Start(position))?;
        let (id, id_length) = read_id(reader)?;
        let (size, size_length) = read_size(reader)?;
        Ok(Header {
            id,
            size,
            data_start: position + id_length + size_length,
        })
    }

    /// The children of a master element held in memory.
    fn children(mut data: &[u8]) -> impl Iterator<Item = Result<(u32, &[u8])>> {
        std::iter::from_fn(move || {
            if data.is_empty() {
                return None;
            }
            let mut cursor = data;
            let parsed = (|| {
                let (id, _) = read_id(&mut cursor)?;
                let (size, _) = read_size(&mut cursor)?;
                let size = size.context("element of unknown size inside the index")?;
                ensure!(size <= cursor.len() as u64, "element runs past its parent");
                Ok((id, size as usize))
            })();
            match parsed {
                Ok((id, size)) => {
                    let (body, rest) = cursor.split_at(size);
                    data = rest;
                    Some(Ok((id, body)))
                }
                Err(err) => {
                    data = &[];
                    Some(Err(err))
                }
            }
        })
    }

    #[derive(Default)]
    struct Found {
        /// Nanoseconds per timestamp unit.
        scale: Option<u64>,
        video_track: Option<u64>,
        cues: Option<Vec<u8>>,
        /// Level-1 positions listed in SeekHeads.
        listed: Vec<u64>,
    }

    impl Found {
        fn complete(&self) -> bool {
            self.cues.is_some() && self.video_track.is_some()
        }
    }

    fn visit<R: Read + Seek>(
        reader: &mut R,
        element: &Header,
        segment_start: u64,
        found: &mut Found,
    ) -> Result<()> {
        let wanted = [SEEK_HEAD, INFO, TRACKS, CUES];
        if !wanted.contains(&element.id) {
            return Ok(());
        }
        let size = element.size.context("index element of unknown size")?;
        let data = read_at(reader, element.data_start, size)?;
        match element.id {
            SEEK_HEAD => {
                for seek in children(&data) {
                    let (id, body) = seek?;
                    if id != SEEK {
                        continue;
                    }
                    let mut target = None;
                    let mut position = None;
                    for child in children(body) {
                        let (id, value) = child?;
                        match id {
                            SEEK_ID => target = Some(uint(value) as u32),
                            SEEK_POSITION => position = Some(uint(value)),
                            _ => {}
                        }
                    }
                    if let (Some(target), Some(position)) = (target, position)
                        && wanted.contains(&target)
                    {
                        found.listed.push(segment_start + position);
                    }
                }
            }
            INFO => {
                for child in children(&data) {
                    let (id, value) = child?;
                    if id == TIMESTAMP_SCALE {
                        found.scale = Some(uint(value));
                    }
                }
            }
            TRACKS => {
                for entry in children(&data) {
                    let (id, body) = entry?;
                    if id != TRACK_ENTRY {
                        continue;
                    }
                    let mut number = None;
                    let mut kind = None;
                    for child in children(body) {
                        let (id, value) = child?;
                        match id {
                            TRACK_NUMBER => number = Some(uint(value)),
                            TRACK_TYPE => kind = Some(uint(value)),
                            _ => {}
                        }
                    }
                    if kind == Some(TRACK_TYPE_VIDEO) && found.video_track.is_none() {
                        found.video_track = number;
                    }
                }
            }
            CUES => found.cues = Some(data),
            _ => {}
        }
        Ok(())
    }

    /// The video track's cue points, with the position of their cluster
    /// (from the start of the segment's data), and where that data ends.
    pub fn keyframes<R: Read + Seek>(
        reader: &mut R,
        length: u64,
    ) -> Result<(Vec<Entry>, Option<u64>)> {
        let ebml = header(reader, 0)?;
        ensure!(ebml.id == EBML, "not a Matroska file");
        let segment = header(
            reader,
            ebml.data_start + ebml.size.context("bad EBML header")?,
        )?;
        ensure!(segment.id == SEGMENT, "no Matroska segment");
        let segment_start = segment.data_start;
        let segment_end = segment
            .size
            .map_or(length, |size| (segment_start + size).min(length));

        let mut found = Found::default();
        let mut visited = HashSet::new();

        // The elements before the first cluster: usually SeekHead, Info and
        // Tracks, and sometimes the Cues.
        let mut position = segment_start;
        let mut first_cluster = None;
        while position < segment_end {
            let element = header(reader, position)?;
            if element.id == CLUSTER {
                first_cluster = Some(position);
                break;
            }
            visited.insert(position);
            visit(reader, &element, segment_start, &mut found)?;
            match element.size {
                Some(size) => position = element.data_start + size,
                None => break,
            }
        }

        // What the SeekHeads point to, which is normally where the Cues are.
        while !found.complete() {
            let Some(next) = found
                .listed
                .iter()
                .copied()
                .find(|p| !visited.contains(p) && *p < segment_end)
            else {
                break;
            };
            visited.insert(next);
            let element = header(reader, next)?;
            visit(reader, &element, segment_start, &mut found)?;
        }

        // Otherwise step over the clusters to the end of the file.
        if !found.complete()
            && let Some(mut position) = first_cluster
        {
            for _ in 0..MAX_SCAN {
                if position >= segment_end {
                    break;
                }
                let element = header(reader, position)?;
                if !visited.contains(&position) {
                    visit(reader, &element, segment_start, &mut found)?;
                }
                if found.complete() {
                    break;
                }
                let Some(size) = element.size else {
                    bail!("the file has no Cues and a cluster of unknown size");
                };
                position = element.data_start + size;
            }
        }

        let track = found.video_track.context("no video track")?;
        let cues = found.cues.context("the file has no Cues (seek index)")?;
        let nanoseconds_per_unit = found.scale.unwrap_or(1_000_000) as f64;

        let mut entries = Vec::new();
        for point in children(&cues) {
            let (id, body) = point?;
            if id != CUE_POINT {
                continue;
            }
            let mut time = None;
            let mut for_video = false;
            let mut cluster = None;
            for child in children(body) {
                let (id, value) = child?;
                match id {
                    CUE_TIME => time = Some(uint(value)),
                    CUE_TRACK_POSITIONS => {
                        let mut this_track = false;
                        let mut position = None;
                        for field in children(value) {
                            let (id, value) = field?;
                            match id {
                                CUE_TRACK => this_track = uint(value) == track,
                                CUE_CLUSTER_POSITION => position = Some(uint(value)),
                                _ => {}
                            }
                        }
                        if this_track {
                            for_video = true;
                            cluster = position;
                        }
                    }
                    _ => {}
                }
            }
            if let (Some(time), true) = (time, for_video) {
                entries.push((time as f64 * nanoseconds_per_unit / 1e9, cluster));
            }
        }
        Ok((entries, Some(segment_end - segment_start)))
    }
}

mod mp4 {
    use super::*;

    /// The boxes in a buffer: (type, contents).
    fn boxes(mut data: &[u8]) -> impl Iterator<Item = Result<([u8; 4], &[u8])>> {
        std::iter::from_fn(move || {
            if data.len() < 8 {
                return None;
            }
            let size = uint(&data[0..4]);
            let kind: [u8; 4] = data[4..8].try_into().unwrap();
            let (header, size) = match size {
                0 => (8, data.len() as u64),
                1 if data.len() >= 16 => (16, uint(&data[8..16])),
                1 => {
                    data = &[];
                    return Some(Err(anyhow::anyhow!("truncated box header")));
                }
                size => (8, size),
            };
            if size < header as u64 || size > data.len() as u64 {
                data = &[];
                return Some(Err(anyhow::anyhow!("box runs past its parent")));
            }
            let body = &data[header..size as usize];
            data = &data[size as usize..];
            Some(Ok((kind, body)))
        })
    }

    fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> Result<Option<&'a [u8]>> {
        for item in boxes(data) {
            let (k, body) = item?;
            if &k == kind {
                return Ok(Some(body));
            }
        }
        Ok(None)
    }

    /// Follows a path of boxes, e.g. mdia/minf/stbl.
    fn path<'a>(mut data: &'a [u8], kinds: &[&[u8; 4]]) -> Result<Option<&'a [u8]>> {
        for kind in kinds {
            match child(data, kind)? {
                Some(body) => data = body,
                None => return Ok(None),
            }
        }
        Ok(Some(data))
    }

    /// Reads big-endian numbers from a box, failing cleanly on short data.
    struct Fields<'a>(&'a [u8]);

    impl Fields<'_> {
        fn take(&mut self, n: usize) -> Result<&[u8]> {
            ensure!(self.0.len() >= n, "box is too short");
            let (value, rest) = self.0.split_at(n);
            self.0 = rest;
            Ok(value)
        }
        fn u8(&mut self) -> Result<u8> {
            Ok(self.take(1)?[0])
        }
        fn u32(&mut self) -> Result<u32> {
            Ok(uint(self.take(4)?) as u32)
        }
        fn u64(&mut self) -> Result<u64> {
            Ok(uint(self.take(8)?))
        }
        fn skip(&mut self, n: usize) -> Result<()> {
            self.take(n).map(|_| ())
        }
    }

    /// Run-length tables: (sample count, value).
    fn table(data: &[u8]) -> Result<Vec<(u32, u32)>> {
        let mut fields = Fields(data);
        fields.skip(4)?; // version and flags
        let count = fields.u32()? as usize;
        ensure!(count <= fields.0.len() / 8, "sample table is truncated");
        (0..count)
            .map(|_| Ok((fields.u32()?, fields.u32()?)))
            .collect()
    }

    fn timescale_of(mdhd_or_mvhd: &[u8]) -> Result<u32> {
        let mut fields = Fields(mdhd_or_mvhd);
        let version = fields.u8()?;
        fields.skip(3)?;
        fields.skip(if version == 1 { 16 } else { 8 })?;
        let timescale = fields.u32()?;
        ensure!(timescale > 0, "timescale of zero");
        Ok(timescale)
    }

    /// The video track's keyframes, with the size of the video's samples
    /// before each, and the size of them all.
    pub fn keyframes<R: Read + Seek>(
        reader: &mut R,
        length: u64,
    ) -> Result<(Vec<Entry>, Option<u64>)> {
        // Find the moov box among the top-level boxes.
        let mut position = 0;
        let moov = loop {
            ensure!(position + 8 <= length, "no moov box");
            let header = read_at(reader, position, 8)?;
            let mut size = uint(&header[0..4]);
            let mut header_length = 8;
            if size == 1 {
                size = uint(&read_at(reader, position + 8, 8)?);
                header_length = 16;
            } else if size == 0 {
                size = length - position;
            }
            ensure!(size >= header_length, "invalid box size");
            if &header[4..8] == b"moov" {
                break read_at(reader, position + header_length, size - header_length)?;
            }
            position += size;
        };

        let movie_timescale = timescale_of(child(&moov, b"mvhd")?.context("no mvhd box")?)?;
        for item in boxes(&moov) {
            let (kind, trak) = item?;
            if &kind != b"trak" {
                continue;
            }
            if let Some(found) = video_keyframes(trak, movie_timescale)? {
                return Ok(found);
            }
        }
        bail!("no video track with samples")
    }

    /// Sample sizes from stsz: one size for every sample, or a table.
    enum SampleSizes {
        Fixed(u64),
        Table(Vec<u32>),
    }

    impl SampleSizes {
        fn read(stsz: &[u8]) -> Result<Self> {
            let mut fields = Fields(stsz);
            fields.skip(4)?; // version and flags
            let size = fields.u32()?;
            let count = fields.u32()? as usize;
            if size != 0 {
                return Ok(Self::Fixed(size as u64));
            }
            ensure!(count <= fields.0.len() / 4, "stsz is truncated");
            Ok(Self::Table(
                (0..count).map(|_| fields.u32()).collect::<Result<_>>()?,
            ))
        }

        /// The size of sample `index`, counting from 0.
        fn get(&self, index: usize) -> u64 {
            match self {
                Self::Fixed(size) => *size,
                Self::Table(sizes) => sizes.get(index).copied().unwrap_or(0) as u64,
            }
        }
    }

    /// Keyframes of a video track, or None for other tracks.
    fn video_keyframes(
        trak: &[u8],
        movie_timescale: u32,
    ) -> Result<Option<(Vec<Entry>, Option<u64>)>> {
        let Some(hdlr) = path(trak, &[b"mdia", b"hdlr"])? else {
            return Ok(None);
        };
        if hdlr.get(8..12) != Some(b"vide") {
            return Ok(None);
        }
        // Disabled tracks and still pictures (chapter images) aren't the
        // movie.
        if let Some(tkhd) = child(trak, b"tkhd")?
            && tkhd.get(3).is_some_and(|flags| flags & 1 == 0)
        {
            return Ok(None);
        }
        let stbl = path(trak, &[b"mdia", b"minf", b"stbl"])?.context("no sample table")?;
        if let Some(stsd) = child(stbl, b"stsd")?
            && matches!(
                stsd.get(12..16),
                Some(b"jpeg" | b"png " | b"mjpa" | b"mjpb")
            )
        {
            return Ok(None);
        }
        let timescale = timescale_of(path(trak, &[b"mdia", b"mdhd"])?.context("no mdhd box")?)?;
        let stts = table(child(stbl, b"stts")?.context("no stts box")?)?;
        if stts.iter().all(|(count, _)| *count == 0) {
            // Fragmented MP4: the samples are described in moof boxes.
            bail!("fragmented MP4 files have no keyframe index");
        }
        let ctts = match child(stbl, b"ctts")? {
            Some(ctts) => table(ctts)?,
            None => Vec::new(),
        };
        let sync: Option<Vec<u32>> = match child(stbl, b"stss")? {
            Some(stss) => {
                let mut fields = Fields(stss);
                fields.skip(4)?;
                let count = fields.u32()? as usize;
                ensure!(count <= fields.0.len() / 4, "stss is truncated");
                Some((0..count).map(|_| fields.u32()).collect::<Result<_>>()?)
            }
            // Without stss every sample is a keyframe.
            None => None,
        };

        let shift = edit_shift(trak, timescale, movie_timescale)?;
        // Without sizes (compact stz2 tables) the keyframes still do.
        let sizes = match child(stbl, b"stsz")? {
            Some(stsz) => Some(SampleSizes::read(stsz)?),
            None => None,
        };
        let mut bytes: u64 = 0;

        let mut entries = Vec::new();
        let mut sync_iter = sync.as_ref().map(|s| s.iter().copied().peekable());
        let mut ctts_runs = ctts.iter().copied();
        let mut ctts_run = ctts_runs.next();
        let mut ctts_left = ctts_run.map_or(0, |(count, _)| count);
        let mut sample: u32 = 1;
        let mut dts: i64 = 0;
        'samples: for (count, delta) in stts {
            for _ in 0..count {
                // The composition offset of this sample.
                while ctts_left == 0 && ctts_run.is_some() {
                    ctts_run = ctts_runs.next();
                    ctts_left = ctts_run.map_or(0, |(count, _)| count);
                }
                let offset = ctts_run.map_or(0, |(_, offset)| offset as i32 as i64);
                ctts_left = ctts_left.saturating_sub(1);

                let is_sync = match &mut sync_iter {
                    Some(iter) => {
                        while iter.peek().is_some_and(|&s| s < sample) {
                            iter.next();
                        }
                        match iter.peek() {
                            Some(&s) => s == sample,
                            None => break 'samples,
                        }
                    }
                    None => true,
                };
                if is_sync {
                    let time = (dts + offset) as f64 / timescale as f64 + shift;
                    entries.push((time, sizes.as_ref().map(|_| bytes)));
                }
                if let Some(sizes) = &sizes {
                    bytes += sizes.get(sample as usize - 1);
                }
                sample = sample.saturating_add(1);
                dts += delta as i64;
            }
        }
        // The rest of the samples, after the last keyframe.
        if let Some(sizes) = &sizes {
            let total = match sizes {
                SampleSizes::Fixed(size) => {
                    let samples: u64 = table(child(stbl, b"stts")?.context("no stts box")?)?
                        .iter()
                        .map(|(count, _)| *count as u64)
                        .sum();
                    size * samples
                }
                SampleSizes::Table(table) => table.iter().map(|s| *s as u64).sum(),
            };
            return Ok(Some((entries, Some(total.max(bytes)))));
        }
        Ok(Some((entries, None)))
    }

    /// How the edit list moves the track's timestamps, in seconds: empty
    /// edits delay it, and the media time of the first real edit is where
    /// presentation starts. Lists with more than one real edit (cut
    /// together scenes) aren't supported.
    fn edit_shift(trak: &[u8], timescale: u32, movie_timescale: u32) -> Result<f64> {
        let Some(elst) = path(trak, &[b"edts", b"elst"])? else {
            return Ok(0.0);
        };
        let mut fields = Fields(elst);
        let version = fields.u8()?;
        fields.skip(3)?;
        let count = fields.u32()?;
        let mut delay = 0.0;
        let mut media_time = None;
        for _ in 0..count {
            let (duration, time) = if version == 1 {
                (fields.u64()?, fields.u64()? as i64)
            } else {
                (fields.u32()? as u64, fields.u32()? as i32 as i64)
            };
            fields.skip(4)?; // rate
            if time == -1 {
                ensure!(media_time.is_none(), "edit list with gaps");
                delay += duration as f64 / movie_timescale as f64;
            } else if media_time.is_none() {
                media_time = Some(time);
            } else {
                bail!("edit list with several edits");
            }
        }
        Ok(delay - media_time.unwrap_or(0) as f64 / timescale as f64)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn ebml(id: u32, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let id_bytes = id.to_be_bytes();
        let skip = id_bytes.iter().take_while(|b| **b == 0).count();
        out.extend_from_slice(&id_bytes[skip..]);
        // 8-byte sizes keep the test simple.
        out.push(0x01);
        out.extend_from_slice(&(body.len() as u64).to_be_bytes()[1..]);
        out.extend_from_slice(body);
        out
    }

    fn ebml_uint(id: u32, value: u64) -> Vec<u8> {
        ebml(id, &value.to_be_bytes())
    }

    fn cue(time: u64, track: u64, cluster: u64) -> Vec<u8> {
        let mut body = ebml_uint(0xB3, time);
        body.extend(ebml(
            0xB7,
            &[ebml_uint(0xF7, track), ebml_uint(0xF1, cluster)].concat(),
        ));
        ebml(0xBB, &body)
    }

    /// A Matroska file whose Cues come after the clusters and are found
    /// through the SeekHead.
    fn matroska(with_seek_head: bool) -> Vec<u8> {
        let info = ebml(0x1549_A966, &ebml_uint(0x2A_D7B1, 1_000_000));
        let tracks = ebml(
            0x1654_AE6B,
            &[
                ebml(0xAE, &[ebml_uint(0xD7, 1), ebml_uint(0x83, 2)].concat()),
                ebml(0xAE, &[ebml_uint(0xD7, 2), ebml_uint(0x83, 1)].concat()),
            ]
            .concat(),
        );
        let cluster = ebml(0x1F43_B675, &[0u8; 64]);
        let cues = ebml(
            0x1C53_BB6B,
            &[
                cue(0, 2, 100),
                cue(500, 1, 150),
                cue(2002, 2, 200),
                cue(4505, 2, 300),
            ]
            .concat(),
        );
        // A SeekHead of fixed size so the positions can be computed.
        let seek = |id: u32, position: u64| {
            ebml(
                0x4DBB,
                &[ebml(0x53AB, &id.to_be_bytes()), ebml_uint(0x53AC, position)].concat(),
            )
        };
        let placeholder = ebml(0x114D_9B74, &seek(0x1C53_BB6B, 0));
        let cues_position = (placeholder.len() + info.len() + tracks.len() + cluster.len()) as u64;
        let seek_head = if with_seek_head {
            ebml(0x114D_9B74, &seek(0x1C53_BB6B, cues_position))
        } else {
            ebml(0xEC, &vec![0; placeholder.len() - 9])
        };
        assert_eq!(seek_head.len(), placeholder.len());
        let segment = [seek_head, info, tracks, cluster, cues].concat();
        [
            ebml(0x1A45_DFA3, &ebml_uint(0x4286, 1)),
            ebml(0x1853_8067, &segment),
        ]
        .concat()
    }

    #[test]
    fn reads_matroska_cues() {
        for with_seek_head in [true, false] {
            let data = matroska(with_seek_head);
            let length = data.len() as u64;
            let (entries, end) = matroska::keyframes(&mut Cursor::new(data), length).unwrap();
            let read = index(entries, end);
            assert_eq!(
                read.times,
                [0.0, 2.002, 4.505],
                "only the video track's cues"
            );
            let bytes = read.bytes.expect("cluster positions");
            assert_eq!(bytes.at, [100, 200, 300]);
            // The segment's data: everything after the EBML header (30
            // bytes) and the segment's own header (12).
            assert_eq!(bytes.end, length - 42);
        }
    }

    fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    fn full_box(kind: &[u8; 4], words: &[u32]) -> Vec<u8> {
        let body: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).collect();
        mp4_box(kind, &body)
    }

    /// One video track at 1/24000 with frames of 1001: 10 frames, keyframes
    /// 1 and 6, a B-frame delay of two frames and an edit list removing it.
    fn mp4(edit: bool) -> Vec<u8> {
        let mvhd = full_box(b"mvhd", &[0, 0, 0, 1000, 0]);
        let mdhd = full_box(b"mdhd", &[0, 0, 0, 24000, 0]);
        let hdlr = full_box(b"hdlr", &[0, 0, u32::from_be_bytes(*b"vide")]);
        let stsd = mp4_box(
            b"stsd",
            &[&[0, 0, 0, 0, 0, 0, 0, 1][..], &mp4_box(b"avc1", &[0; 8])].concat(),
        );
        let stts = full_box(b"stts", &[0, 1, 10, 1001]);
        let ctts = full_box(b"ctts", &[0, 1, 10, 2002]);
        let stss = full_box(b"stss", &[0, 2, 1, 6]);
        let stsz = full_box(
            b"stsz",
            &[0, 0, 10, 5000, 100, 100, 100, 100, 4000, 200, 200, 200, 200],
        );
        let stbl = mp4_box(b"stbl", &[stsd, stts, ctts, stss, stsz].concat());
        let minf = mp4_box(b"minf", &stbl);
        let mdia = mp4_box(b"mdia", &[mdhd, hdlr, minf].concat());
        let tkhd = full_box(b"tkhd", &[0x0000_0003, 0, 0]);
        let mut trak = [tkhd, mdia].concat();
        if edit {
            // An empty edit of half a second, then the media from 2002.
            let elst = full_box(b"elst", &[0, 2, 500, u32::MAX, 0x10000, 417, 2002, 0x10000]);
            trak.extend(mp4_box(b"edts", &elst));
        }
        let trak = mp4_box(b"trak", &trak);
        let moov = mp4_box(b"moov", &[mvhd, trak].concat());
        [
            mp4_box(b"ftyp", b"isom\0\0\0\0"),
            mp4_box(b"mdat", &[0; 32]),
            moov,
        ]
        .concat()
    }

    #[test]
    fn reads_mp4_sample_tables() {
        let frame = 1001.0 / 24000.0;
        let data = mp4(false);
        let length = data.len() as u64;
        let (entries, end) = mp4::keyframes(&mut Cursor::new(data), length).unwrap();
        let read = index(entries, end);
        let times = read.times;
        let expected = [2.0 * frame, 7.0 * frame];
        assert!(
            times
                .iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 1e-9)
                && times.len() == 2,
            "{times:?}"
        );
        // The video's samples before each keyframe, and all of them.
        assert_eq!(
            read.bytes,
            Some(Bytes {
                at: vec![0, 5400],
                end: 10200
            })
        );

        let data = mp4(true);
        let length = data.len() as u64;
        let times = index_of(mp4::keyframes(&mut Cursor::new(data), length).unwrap()).times;
        let expected = [0.5, 0.5 + 5.0 * frame];
        assert!(
            times
                .iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 1e-9)
                && times.len() == 2,
            "{times:?}"
        );
    }

    fn index_of((entries, end): (Vec<Entry>, Option<u64>)) -> Index {
        index(entries, end)
    }

    #[test]
    fn reads_scan_output() {
        let mut parser = ScanParser::default();
        for line in [
            "packet|pts_time=1.523000|flags=__",
            "packet|pts_time=1.483000|flags=K__",
            "packet|pts_time=N/A|flags=K__",
            "packet|pts_time=3.986000|flags=K_D",
            "packet|pts_time=3.986000|flags=K__",
            "stream|has_b_frames=2",
            "format|start_time=1.478000",
        ] {
            parser.line(line);
        }
        assert!(parser.reorders);
        assert_eq!(
            parser.finish().unwrap(),
            Scan {
                start: 1.478,
                times: vec![1.483, 3.986]
            }
        );
        let mut empty = ScanParser::default();
        empty.line("packet|pts_time=0.5|flags=__");
        assert!(empty.finish().is_err());
    }

    #[test]
    fn rejects_other_files() {
        let mut empty = Cursor::new(vec![0u8; 16]);
        assert!(matroska::keyframes(&mut empty, 16).is_err());
        assert!(mp4::keyframes(&mut empty, 16).is_err());
    }
}
