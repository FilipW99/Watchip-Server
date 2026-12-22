//! Reading text subtitle tracks out of Matroska (MKV) data.
//!
//! Two ways in: [`read_indexed`] reads only the subtitle blocks of a file,
//! finding them through its Cues (the seek index), and [`StreamReader`]
//! parses a Matroska stream from start to end, such as ffmpeg's output on
//! a pipe.
//!
//! mkvmerge and ffmpeg both put every subtitle block in the Cues, with its
//! cluster and its place in the cluster, so a movie's subtitles take a few
//! thousand small reads instead of reading the whole file.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek};

use anyhow::{Context, Result, bail, ensure};
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::media::ebml::{self, children, parse_header, uint};

const EBML_HEADER: u32 = 0x1A45_DFA3;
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
const TRACK_UID: u32 = 0x73C5;
const TRACK_TYPE: u32 = 0x83;
const CODEC_ID: u32 = 0x86;
const CODEC_PRIVATE: u32 = 0x63A2;
const LANGUAGE: u32 = 0x22_B59C;
const CONTENT_ENCODINGS: u32 = 0x6D80;
const CONTENT_ENCODING: u32 = 0x6240;
const CONTENT_ENCODING_SCOPE: u32 = 0x5032;
const CONTENT_ENCODING_TYPE: u32 = 0x5033;
const CONTENT_COMPRESSION: u32 = 0x5034;
const CONTENT_COMP_ALGO: u32 = 0x4254;
const CONTENT_COMP_SETTINGS: u32 = 0x4255;
const CUES: u32 = 0x1C53_BB6B;
const CUE_POINT: u32 = 0xBB;
const CUE_TIME: u32 = 0xB3;
const CUE_TRACK_POSITIONS: u32 = 0xB7;
const CUE_TRACK: u32 = 0xF7;
const CUE_CLUSTER_POSITION: u32 = 0xF1;
const CUE_RELATIVE_POSITION: u32 = 0xF0;
const CUE_DURATION: u32 = 0xB2;
const TAGS: u32 = 0x1254_C367;
const TAG: u32 = 0x7373;
const TARGETS: u32 = 0x63C0;
const TAG_TRACK_UID: u32 = 0x63C5;
const SIMPLE_TAG: u32 = 0x67C8;
const TAG_NAME: u32 = 0x45A3;
const TAG_STRING: u32 = 0x4487;
const CLUSTER: u32 = 0x1F43_B675;
const CLUSTER_TIMESTAMP: u32 = 0xE7;
const SIMPLE_BLOCK: u32 = 0xA3;
const BLOCK_GROUP: u32 = 0xA0;
const BLOCK: u32 = 0xA1;
const BLOCK_DURATION: u32 = 0x9B;

const TRACK_TYPE_VIDEO: u64 = 1;
const TRACK_TYPE_AUDIO: u64 = 2;
const TRACK_TYPE_SUBTITLE: u64 = 0x11;
const TRACK_TYPE_METADATA: u64 = 0x21;

/// Nanoseconds per timestamp unit when the file doesn't say.
const DEFAULT_SCALE: u64 = 1_000_000;
/// Largest subtitle block accepted. Text subtitles are a few hundred bytes.
const MAX_BLOCK: u64 = 4 * 1024 * 1024;

/// How a track's blocks are stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Compression {
    None,
    Zlib,
    /// These bytes were cut from the start of every block.
    HeaderStripping(Vec<u8>),
    /// Something Watchip can't undo (bzip2, LZO, encryption).
    Unsupported(String),
}

#[derive(Debug, Clone)]
pub struct Track {
    pub number: u64,
    pub uid: Option<u64>,
    pub kind: u64,
    pub codec_id: String,
    pub private: Option<Vec<u8>>,
    /// ISO 639-2 as written, "eng" when the file doesn't say (Matroska's
    /// default, which ffmpeg reports too).
    pub language: String,
    pub compression: Compression,
}

impl Track {
    /// A block's contents with the track's compression undone.
    pub fn decode(&self, data: &[u8]) -> Result<Vec<u8>> {
        match &self.compression {
            Compression::None => Ok(data.to_vec()),
            Compression::Zlib => {
                let mut out = Vec::new();
                flate2::read::ZlibDecoder::new(data)
                    .take(MAX_BLOCK)
                    .read_to_end(&mut out)
                    .context("decompressing a subtitle block")?;
                Ok(out)
            }
            Compression::HeaderStripping(prefix) => {
                let mut out = prefix.clone();
                out.extend_from_slice(data);
                Ok(out)
            }
            Compression::Unsupported(what) => bail!("track {} uses {what}", self.number),
        }
    }
}

fn parse_compression(encodings: &[u8], private: &mut Option<Vec<u8>>) -> Result<Compression> {
    let mut found = Vec::new();
    for encoding in children(encodings) {
        let (id, body) = encoding?;
        if id == CONTENT_ENCODING {
            found.push(body);
        }
    }
    let [encoding] = found.as_slice() else {
        return Ok(if found.is_empty() {
            Compression::None
        } else {
            Compression::Unsupported("several content encodings".into())
        });
    };
    let mut scope = 1;
    let mut kind = 0;
    let mut algo = 0;
    let mut settings = Vec::new();
    for child in children(encoding) {
        let (id, value) = child?;
        match id {
            CONTENT_ENCODING_SCOPE => scope = uint(value),
            CONTENT_ENCODING_TYPE => kind = uint(value),
            CONTENT_COMPRESSION => {
                for child in children(value) {
                    let (id, value) = child?;
                    match id {
                        CONTENT_COMP_ALGO => algo = uint(value),
                        CONTENT_COMP_SETTINGS => settings = value.to_vec(),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    if kind != 0 {
        return Ok(Compression::Unsupported("encryption".into()));
    }
    let compression = match algo {
        0 => Compression::Zlib,
        3 => Compression::HeaderStripping(settings),
        1 => return Ok(Compression::Unsupported("bzip2 compression".into())),
        2 => return Ok(Compression::Unsupported("LZO compression".into())),
        other => return Ok(Compression::Unsupported(format!("compression {other}"))),
    };
    if scope & 2 != 0 {
        // The codec private data is compressed too.
        match (&compression, private.as_deref()) {
            (Compression::Zlib, Some(data)) => {
                let track = Track {
                    number: 0,
                    uid: None,
                    kind: 0,
                    codec_id: String::new(),
                    private: None,
                    language: String::new(),
                    compression: Compression::Zlib,
                };
                *private = Some(track.decode(data)?);
            }
            (_, None) => {}
            _ => return Ok(Compression::Unsupported("compressed codec data".into())),
        }
    }
    Ok(if scope & 1 != 0 {
        compression
    } else {
        Compression::None
    })
}

/// The track entries of a Tracks element.
pub fn parse_tracks(data: &[u8]) -> Result<Vec<Track>> {
    let mut tracks = Vec::new();
    for entry in children(data) {
        let (id, body) = entry?;
        if id != TRACK_ENTRY {
            continue;
        }
        let mut number = None;
        let mut uid = None;
        let mut kind = 0;
        let mut codec_id = String::new();
        let mut private = None;
        let mut language = "eng".to_string();
        let mut encodings = None;
        for child in children(body) {
            let (id, value) = child?;
            match id {
                TRACK_NUMBER => number = Some(uint(value)),
                TRACK_UID => uid = Some(uint(value)),
                TRACK_TYPE => kind = uint(value),
                CODEC_ID => codec_id = ebml::string(value),
                CODEC_PRIVATE => private = Some(value.to_vec()),
                LANGUAGE => language = ebml::string(value),
                CONTENT_ENCODINGS => encodings = Some(value),
                _ => {}
            }
        }
        let compression = match encodings {
            Some(encodings) => parse_compression(encodings, &mut private)?,
            None => Compression::None,
        };
        tracks.push(Track {
            number: number.context("track without a number")?,
            uid,
            kind,
            codec_id,
            private,
            language,
            compression,
        });
    }
    Ok(tracks)
}

/// The tracks ffmpeg makes streams of, with their stream indexes (as
/// ffprobe reports them and `-map 0:N` takes). ffmpeg skips tracks of other
/// types, tracks without a codec and tracks whose codec doesn't fit their
/// type; see `matroska_parse_tracks` in libavformat/matroskadec.c.
pub fn stream_indexes(tracks: &[Track]) -> Vec<(i64, &Track)> {
    tracks
        .iter()
        .filter(|track| {
            let first = track.codec_id.chars().next();
            match track.kind {
                TRACK_TYPE_VIDEO => first == Some('V'),
                TRACK_TYPE_AUDIO => first == Some('A'),
                TRACK_TYPE_SUBTITLE | TRACK_TYPE_METADATA => {
                    matches!(first, Some('D') | Some('S'))
                }
                _ => false,
            }
        })
        .enumerate()
        .map(|(index, track)| (index as i64, track))
        .collect()
}

/// The text subtitle codecs read here, by Matroska codec ID: ffmpeg's codec
/// name for them.
pub fn text_codec(track: &Track) -> Option<&'static str> {
    if track.kind != TRACK_TYPE_SUBTITLE {
        return None;
    }
    match track.codec_id.as_str() {
        "S_TEXT/UTF8" | "S_TEXT/ASCII" => Some("subrip"),
        "S_TEXT/ASS" | "S_ASS" => Some("ass"),
        "S_TEXT/SSA" | "S_SSA" => Some("ssa"),
        "S_TEXT/WEBVTT" => Some("webvtt"),
        _ => None,
    }
}

/// One subtitle block: its track, its time in timestamp units, how long
/// it shows (if the block says) and its contents, still compressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block<'a> {
    pub track: u64,
    /// Relative to the cluster's timestamp.
    pub timecode: i16,
    pub duration: Option<u64>,
    pub data: &'a [u8],
}

/// Parses the body of a SimpleBlock or BlockGroup.
pub fn parse_block(id: u32, body: &[u8]) -> Result<Block<'_>> {
    let (block, duration) = match id {
        SIMPLE_BLOCK => (body, None),
        BLOCK_GROUP => {
            let mut block = None;
            let mut duration = None;
            for child in children(body) {
                let (id, value) = child?;
                match id {
                    BLOCK => block = Some(value),
                    BLOCK_DURATION => duration = Some(uint(value)),
                    _ => {}
                }
            }
            (block.context("block group without a block")?, duration)
        }
        other => bail!("element {other:#x} isn't a block"),
    };
    let (track, length) = ebml::track_number(block)?;
    ensure!(block.len() >= length + 3, "block is too short");
    let timecode = i16::from_be_bytes([block[length], block[length + 1]]);
    let flags = block[length + 2];
    // Subtitle muxers never lace; laced blocks hold several frames.
    ensure!(flags & 0x06 == 0, "laced subtitle block");
    Ok(Block {
        track,
        timecode,
        duration,
        data: &block[length + 3..],
    })
}

/// A subtitle block listed in the Cues.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CuedBlock {
    track: u64,
    /// Timestamp units.
    time: u64,
    duration: Option<u64>,
    /// File position of the cluster.
    cluster: u64,
    /// From the start of the cluster's contents to the block.
    relative: u64,
}

/// What [`read_indexed`] needs from a file's head and index.
pub struct Layout {
    /// Nanoseconds per timestamp unit.
    pub scale: u64,
    pub tracks: Vec<Track>,
    cues: Option<Vec<u8>>,
    /// NUMBER_OF_FRAMES statistics tags (mkvmerge writes them), by track UID.
    frames: HashMap<u64, u64>,
    segment_start: u64,
    first_cluster: Option<u64>,
}

impl Layout {
    /// Reads the elements before the first cluster and those the SeekHeads
    /// point to (the Cues and Tags are usually at the end of the file).
    pub fn read<R: Read + Seek>(reader: &mut R, length: u64) -> Result<Layout> {
        let head = ebml::header_at(reader, 0)?;
        ensure!(head.id == EBML_HEADER, "not a Matroska file");
        let segment_at = head.length + head.size.context("bad EBML header")?;
        let segment = ebml::header_at(reader, segment_at)?;
        ensure!(segment.id == SEGMENT, "no Matroska segment");
        let segment_start = segment_at + segment.length;
        let segment_end = segment
            .size
            .map_or(length, |size| (segment_start + size).min(length));

        let mut layout = Layout {
            scale: DEFAULT_SCALE,
            tracks: Vec::new(),
            cues: None,
            frames: HashMap::new(),
            segment_start,
            first_cluster: None,
        };
        let mut listed = Vec::new();
        let mut visited = Vec::new();
        let mut position = segment_start;
        while position < segment_end {
            let header = ebml::header_at(reader, position)?;
            if header.id == CLUSTER {
                layout.first_cluster = Some(position);
                break;
            }
            visited.push(position);
            layout.visit(reader, position, header, &mut listed)?;
            match header.size {
                Some(size) => position += header.length + size,
                None => break,
            }
        }
        while let Some(next) = listed
            .iter()
            .copied()
            .find(|p| !visited.contains(p) && *p < segment_end)
        {
            visited.push(next);
            let header = ebml::header_at(reader, next)?;
            layout.visit(reader, next, header, &mut listed)?;
        }
        Ok(layout)
    }

    fn visit<R: Read + Seek>(
        &mut self,
        reader: &mut R,
        position: u64,
        header: ebml::Header,
        listed: &mut Vec<u64>,
    ) -> Result<()> {
        if !matches!(header.id, SEEK_HEAD | INFO | TRACKS | CUES | TAGS) {
            return Ok(());
        }
        let size = header.size.context("index element of unknown size")?;
        let data = ebml::read_at(reader, position + header.length, size)?;
        match header.id {
            SEEK_HEAD => {
                for seek in children(&data) {
                    let (id, body) = seek?;
                    if id != SEEK {
                        continue;
                    }
                    let mut target = None;
                    let mut at = None;
                    for child in children(body) {
                        let (id, value) = child?;
                        match id {
                            SEEK_ID => target = Some(uint(value) as u32),
                            SEEK_POSITION => at = Some(uint(value)),
                            _ => {}
                        }
                    }
                    if let (Some(target), Some(at)) = (target, at)
                        && matches!(target, SEEK_HEAD | INFO | TRACKS | CUES | TAGS)
                    {
                        listed.push(self.segment_start + at);
                    }
                }
            }
            INFO => {
                for child in children(&data) {
                    let (id, value) = child?;
                    if id == TIMESTAMP_SCALE && uint(value) > 0 {
                        self.scale = uint(value);
                    }
                }
            }
            TRACKS => self.tracks = parse_tracks(&data)?,
            CUES => self.cues = Some(data),
            TAGS => self.read_tags(&data)?,
            _ => {}
        }
        Ok(())
    }

    fn read_tags(&mut self, data: &[u8]) -> Result<()> {
        for tag in children(data) {
            let (id, body) = tag?;
            if id != TAG {
                continue;
            }
            let mut uids = Vec::new();
            let mut frames = None;
            for child in children(body) {
                let (id, value) = child?;
                match id {
                    TARGETS => {
                        for target in children(value) {
                            let (id, value) = target?;
                            if id == TAG_TRACK_UID {
                                uids.push(uint(value));
                            }
                        }
                    }
                    SIMPLE_TAG => {
                        let mut name = None;
                        let mut text = None;
                        for field in children(value) {
                            let (id, value) = field?;
                            match id {
                                TAG_NAME => name = Some(ebml::string(value)),
                                TAG_STRING => text = Some(ebml::string(value)),
                                _ => {}
                            }
                        }
                        if name.as_deref() == Some("NUMBER_OF_FRAMES") {
                            frames = text.and_then(|t| t.trim().parse::<u64>().ok());
                        }
                    }
                    _ => {}
                }
            }
            if let (Some(frames), [uid]) = (frames, uids.as_slice()) {
                self.frames.insert(*uid, frames);
            }
        }
        Ok(())
    }

    /// Where the subtitle blocks of `tracks` are, from the Cues. Fails when
    /// the Cues don't list them all, as far as can be told.
    fn cued_blocks(&self, tracks: &[&Track]) -> Result<Vec<CuedBlock>> {
        let cues = self.cues.as_deref().context("the file has no Cues")?;
        let wanted: Vec<u64> = tracks.iter().map(|t| t.number).collect();
        let mut blocks = Vec::new();
        for point in children(cues) {
            let (id, body) = point?;
            if id != CUE_POINT {
                continue;
            }
            let mut time = None;
            let mut positions = Vec::new();
            for child in children(body) {
                let (id, value) = child?;
                match id {
                    CUE_TIME => time = Some(uint(value)),
                    CUE_TRACK_POSITIONS => positions.push(value),
                    _ => {}
                }
            }
            for position in positions {
                let mut track = None;
                let mut cluster = None;
                let mut relative = None;
                let mut duration = None;
                for child in children(position) {
                    let (id, value) = child?;
                    match id {
                        CUE_TRACK => track = Some(uint(value)),
                        CUE_CLUSTER_POSITION => cluster = Some(uint(value)),
                        CUE_RELATIVE_POSITION => relative = Some(uint(value)),
                        CUE_DURATION => duration = Some(uint(value)),
                        _ => {}
                    }
                }
                let Some(track) = track.filter(|t| wanted.contains(t)) else {
                    continue;
                };
                let time = time.context("cue point without a time")?;
                let cluster = cluster.context("cue without a cluster position")?;
                // Older muxers only say which cluster; finding the block
                // would mean reading through the cluster.
                let relative = relative.context("the Cues don't say where blocks are")?;
                blocks.push(CuedBlock {
                    track,
                    time,
                    duration,
                    cluster: self.segment_start + cluster,
                    relative,
                });
            }
        }
        blocks.sort_by_key(|b| (b.cluster, b.relative));
        blocks.dedup_by_key(|b| (b.cluster, b.relative));

        for track in tracks {
            let listed = blocks.iter().filter(|b| b.track == track.number).count() as u64;
            let expected = track.uid.and_then(|uid| self.frames.get(&uid)).copied();
            match expected {
                Some(expected) => ensure!(
                    listed >= expected,
                    "the Cues list {listed} of track {}'s {expected} blocks",
                    track.number
                ),
                // An empty track or one left out of the Cues: can't tell.
                None => ensure!(
                    listed > 0,
                    "the Cues list no blocks of track {}",
                    track.number
                ),
            }
        }
        Ok(blocks)
    }

    /// The time ffmpeg counts from, in timestamp units: the earliest block
    /// near the start of the first cluster. ffmpeg subtracts the file's
    /// start time from the times it writes, and so does Watchip.
    pub fn start<R: Read + Seek>(&self, reader: &mut R, length: u64) -> Result<i64> {
        let Some(cluster) = self.first_cluster else {
            return Ok(0);
        };
        let header = ebml::header_at(reader, cluster)?;
        let data_start = cluster + header.length;
        let available = header
            .size
            .unwrap_or(u64::MAX)
            .min(length.saturating_sub(data_start))
            .min(64 * 1024);
        let data = ebml::read_at(reader, data_start, available)?;
        let mut cluster_time = 0i64;
        let mut earliest: Option<i64> = None;
        let mut rest = data.as_slice();
        for _ in 0..64 {
            let Some(header) = parse_header(rest)? else {
                break;
            };
            let start = header.length as usize;
            let Some(size) = header.size else { break };
            let end = (start as u64).saturating_add(size).min(rest.len() as u64) as usize;
            let body = &rest[start..end];
            match header.id {
                CLUSTER_TIMESTAMP => cluster_time = uint(body) as i64,
                SIMPLE_BLOCK | BLOCK_GROUP => {
                    // The block header is enough, even if the body was cut.
                    let block = if header.id == BLOCK_GROUP {
                        parse_header(body)?
                            .filter(|h| h.id == BLOCK)
                            .map(|h| &body[(h.length as usize).min(body.len())..])
                    } else {
                        Some(body)
                    };
                    if let Some(block) = block
                        && let Ok((_, length)) = ebml::track_number(block)
                        && block.len() >= length + 2
                    {
                        let timecode = i16::from_be_bytes([block[length], block[length + 1]]);
                        let time = cluster_time + timecode as i64;
                        earliest = Some(earliest.map_or(time, |e| e.min(time)));
                    }
                }
                _ => {}
            }
            if end < start + size as usize {
                break;
            }
            rest = &rest[end..];
        }
        Ok(earliest.unwrap_or(cluster_time))
    }
}

/// A subtitle block read from a file.
pub struct ReadBlock {
    pub track: u64,
    /// Timestamp units.
    pub time: u64,
    pub duration: Option<u64>,
    /// Decompressed.
    pub data: Vec<u8>,
}

/// Blocks closer together than this are read in one go: on a hard disk,
/// reading this much takes about as long as moving the head.
const GAP: u64 = 512 * 1024;
/// Most read in one go.
const SPAN: u64 = 8 * 1024 * 1024;
/// Read past a block's position, for its contents.
const TAIL: u64 = 16 * 1024;

/// How much reading through the Cues took.
#[derive(Debug, Default, Clone, Copy)]
pub struct ReadStats {
    pub blocks: usize,
    /// Separate reads, each a seek on a hard disk.
    pub reads: usize,
    pub bytes: u64,
}

/// Reads the subtitle blocks of `tracks` through the Cues, starting with
/// the first at or after `first_time` (timestamp units) and wrapping round
/// to the start, so what's needed first comes first. Fails when the Cues
/// can't be used: before reading anything when they don't list every block,
/// or part way through when blocks aren't where they say.
pub fn read_indexed(
    file: &mut File,
    length: u64,
    layout: &Layout,
    tracks: &[&Track],
    first_time: u64,
    mut emit: impl FnMut(ReadBlock),
) -> Result<ReadStats> {
    for track in tracks {
        if let Compression::Unsupported(what) = &track.compression {
            bail!("track {} uses {what}", track.number);
        }
    }
    let blocks = layout.cued_blocks(tracks)?;
    let begin = blocks
        .iter()
        .position(|b| b.time >= first_time)
        .unwrap_or(0);
    let ordered = blocks[begin..].iter().chain(&blocks[..begin]);

    // The cluster header is 4 bytes of ID and 1 to 8 of size; the length
    // used by the last cluster is tried first.
    let mut size_length = 8u64;
    let mut failures = 0usize;
    let mut stats = ReadStats::default();
    let mut group: Vec<&CuedBlock> = Vec::new();
    let mut flush = |group: &mut Vec<&CuedBlock>, size_length: &mut u64| -> Result<()> {
        let Some(first) = group.first() else {
            return Ok(());
        };
        let span_start = first.cluster + 5 + first.relative;
        let last = group.last().unwrap();
        let span_end = (last.cluster + 12 + last.relative + TAIL).min(length);
        if span_start >= span_end {
            group.clear();
            return Ok(());
        }
        let span = ebml::read_at(file, span_start, span_end - span_start)?;
        stats.reads += 1;
        stats.bytes += span.len() as u64;
        for cued in group.drain(..) {
            match find_block(file, length, &span, span_start, cued, *size_length) {
                Ok(found) => {
                    *size_length = found.size_length;
                    let track = tracks.iter().find(|t| t.number == cued.track).unwrap();
                    stats.blocks += 1;
                    match track.decode(&found.data) {
                        Ok(data) => emit(ReadBlock {
                            track: cued.track,
                            time: cued.time,
                            duration: found.duration.or(cued.duration),
                            data,
                        }),
                        Err(err) => {
                            failures += 1;
                            tracing::debug!("subtitle block at {}: {err:#}", cued.cluster);
                        }
                    }
                }
                Err(err) => {
                    failures += 1;
                    tracing::debug!("subtitle block in cluster {}: {err:#}", cued.cluster);
                }
            }
        }
        // A few bad blocks are skipped; many mean the index is wrong.
        ensure!(
            failures <= 10,
            "{failures} subtitle blocks weren't where the Cues said"
        );
        Ok(())
    };
    for cued in ordered {
        let start = cued.cluster + cued.relative;
        if let Some(first) = group.first() {
            let first_start = first.cluster + first.relative;
            let previous = group.last().unwrap();
            let previous_start = previous.cluster + previous.relative;
            if start < previous_start
                || start - previous_start > GAP
                || start + TAIL - first_start > SPAN
            {
                flush(&mut group, &mut size_length)?;
            }
        }
        group.push(cued);
    }
    flush(&mut group, &mut size_length)?;
    Ok(stats)
}

/// A cued block as found in the file: duration and contents (compressed).
struct Found {
    duration: Option<u64>,
    data: Vec<u8>,
    /// Length of the cluster's size field, to try first next time.
    size_length: u64,
}

/// Finds a cued block in `span` (file bytes from `span_start`). Tries each
/// possible cluster header length, the last one found first; a candidate
/// must hold a block of the cued track.
fn find_block(
    file: &mut File,
    length: u64,
    span: &[u8],
    span_start: u64,
    cued: &CuedBlock,
    preferred: u64,
) -> Result<Found> {
    let candidates = std::iter::once(preferred).chain((1..=8).filter(|&l| l != preferred));
    for size_length in candidates {
        let position = cued.cluster + 4 + size_length + cued.relative;
        let Some(data) = position
            .checked_sub(span_start)
            .and_then(|offset| span.get(offset as usize..))
        else {
            continue;
        };
        let Ok(Some(header)) = parse_header(data) else {
            continue;
        };
        if !matches!(header.id, SIMPLE_BLOCK | BLOCK_GROUP) {
            continue;
        }
        let Some(size) = header.size.filter(|&s| s <= MAX_BLOCK) else {
            continue;
        };
        let end = header.length + size;
        let read;
        let body = if end <= data.len() as u64 {
            &data[header.length as usize..end as usize]
        } else if position + end <= length {
            // Larger than what was read: read it on its own.
            read = ebml::read_at(file, position + header.length, size)?;
            &read[..]
        } else {
            continue;
        };
        if let Ok(block) = parse_block(header.id, body)
            && block.track == cued.track
        {
            return Ok(Found {
                duration: block.duration,
                data: block.data.to_vec(),
                size_length,
            });
        }
    }
    bail!("no block of track {} at the cued place", cued.track)
}

/// What a Matroska stream holds, in order.
#[derive(Debug)]
pub enum Item {
    Tracks(Vec<Track>),
    Block {
        track: u64,
        /// Timestamp units.
        time: i64,
        duration: Option<u64>,
        data: Vec<u8>,
    },
}

/// Parses a Matroska stream as it arrives, such as ffmpeg writing to a
/// pipe: segments and clusters may have unknown sizes.
pub struct StreamReader<R> {
    reader: R,
    buffer: Vec<u8>,
    eof: bool,
    tracks: Vec<Track>,
    /// Nanoseconds per timestamp unit.
    pub scale: u64,
    cluster_time: i64,
}

impl<R: AsyncRead + Unpin> StreamReader<R> {
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            buffer: Vec::new(),
            eof: false,
            tracks: Vec::new(),
            scale: DEFAULT_SCALE,
            cluster_time: 0,
        }
    }

    /// Reads until `buffer` holds at least `wanted` bytes or the stream
    /// ends.
    async fn fill(&mut self, wanted: usize) -> Result<bool> {
        while self.buffer.len() < wanted && !self.eof {
            let mut chunk = [0u8; 64 * 1024];
            let read = self.reader.read(&mut chunk).await?;
            if read == 0 {
                self.eof = true;
            }
            self.buffer.extend_from_slice(&chunk[..read]);
        }
        Ok(self.buffer.len() >= wanted)
    }

    /// The next track list or block; None at the end of the stream.
    pub async fn next(&mut self) -> Result<Option<Item>> {
        loop {
            let header = loop {
                if let Some(header) = parse_header(&self.buffer)? {
                    break header;
                }
                if !self.fill(self.buffer.len() + 1).await? {
                    if self.buffer.is_empty() {
                        return Ok(None);
                    }
                    bail!("the stream ends inside an element header");
                }
            };
            let start = header.length as usize;
            if matches!(header.id, SEGMENT | CLUSTER) {
                // Step inside; their children follow.
                self.buffer.drain(..start);
                continue;
            }
            let size = header
                .size
                .with_context(|| format!("element {:#x} of unknown size", header.id))?;
            let wanted = matches!(
                header.id,
                INFO | TRACKS | CLUSTER_TIMESTAMP | SIMPLE_BLOCK | BLOCK_GROUP
            );
            if !wanted {
                self.skip(start as u64 + size).await?;
                continue;
            }
            ensure!(
                size <= 64 * 1024 * 1024,
                "element of {size} bytes is too large"
            );
            let end = start + size as usize;
            if !self.fill(end).await? {
                bail!("the stream ends inside an element");
            }
            let body: Vec<u8> = self.buffer[start..end].to_vec();
            self.buffer.drain(..end);
            match header.id {
                INFO => {
                    for child in children(&body) {
                        let (id, value) = child?;
                        if id == TIMESTAMP_SCALE && uint(value) > 0 {
                            self.scale = uint(value);
                        }
                    }
                }
                TRACKS => {
                    self.tracks = parse_tracks(&body)?;
                    return Ok(Some(Item::Tracks(self.tracks.clone())));
                }
                CLUSTER_TIMESTAMP => self.cluster_time = uint(&body) as i64,
                _ => {
                    let block = parse_block(header.id, &body)?;
                    let track = self
                        .tracks
                        .iter()
                        .find(|t| t.number == block.track)
                        .context("block of an unknown track")?;
                    return Ok(Some(Item::Block {
                        track: block.track,
                        time: self.cluster_time + block.timecode as i64,
                        duration: block.duration,
                        data: track.decode(block.data)?,
                    }));
                }
            }
        }
    }

    async fn skip(&mut self, mut count: u64) -> Result<()> {
        let buffered = (self.buffer.len() as u64).min(count);
        self.buffer.drain(..buffered as usize);
        count -= buffered;
        while count > 0 {
            if !self.fill(1).await? {
                bail!("the stream ends inside an element");
            }
            let take = (self.buffer.len() as u64).min(count);
            self.buffer.drain(..take as usize);
            count -= take;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    /// An element: ID bytes as written, then the size in `size_length`
    /// bytes.
    fn sized(id: u32, body: &[u8], size_length: usize) -> Vec<u8> {
        let mut out: Vec<u8> = id
            .to_be_bytes()
            .into_iter()
            .skip_while(|&b| b == 0)
            .collect();
        let marker = 1u64 << (7 * size_length);
        let size = (body.len() as u64 | marker).to_be_bytes();
        out.extend_from_slice(&size[8 - size_length..]);
        out.extend_from_slice(body);
        out
    }

    fn el(id: u32, body: &[u8]) -> Vec<u8> {
        sized(id, body, if body.len() < 127 { 1 } else { 4 })
    }

    fn uint_el(id: u32, value: u64) -> Vec<u8> {
        el(id, &value.to_be_bytes())
    }

    fn block_group(track: u8, timecode: i16, duration: u64, data: &[u8]) -> Vec<u8> {
        let mut block = vec![0x80 | track];
        block.extend(timecode.to_be_bytes());
        block.push(0);
        block.extend_from_slice(data);
        [el(BLOCK, &block), uint_el(BLOCK_DURATION, duration)].concat()
    }

    fn track(number: u64, kind: u64, codec: &str, extra: &[u8]) -> Vec<u8> {
        let body = [
            uint_el(TRACK_NUMBER, number),
            uint_el(TRACK_UID, 100 + number),
            uint_el(TRACK_TYPE, kind),
            el(CODEC_ID, codec.as_bytes()),
            extra.to_vec(),
        ]
        .concat();
        el(TRACK_ENTRY, &body)
    }

    fn zlib(data: &[u8]) -> Vec<u8> {
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    fn compression(algo: u64, settings: &[u8]) -> Vec<u8> {
        let compression = [
            uint_el(CONTENT_COMP_ALGO, algo),
            el(CONTENT_COMP_SETTINGS, settings),
        ];
        let encoding = [
            uint_el(CONTENT_ENCODING_SCOPE, 1),
            uint_el(CONTENT_ENCODING_TYPE, 0),
            el(CONTENT_COMPRESSION, &compression.concat()),
        ];
        el(CONTENT_ENCODINGS, &el(CONTENT_ENCODING, &encoding.concat()))
    }

    /// A file with a video track, an unknown track type, an SRT track
    /// compressed with zlib and an SRT track with header stripping, two
    /// clusters, and Cues pointing at every subtitle block.
    fn sample(listed_frames: u64) -> Vec<u8> {
        let tracks = el(
            TRACKS,
            &[
                track(1, TRACK_TYPE_VIDEO, "V_MPEG4/ISO/AVC", &[]),
                track(2, 0x12, "B_VOBBTN", &[]),
                track(3, TRACK_TYPE_SUBTITLE, "S_TEXT/UTF8", &compression(0, &[])),
                track(
                    4,
                    TRACK_TYPE_SUBTITLE,
                    "S_TEXT/UTF8",
                    &compression(3, b"Hej "),
                ),
            ]
            .concat(),
        );
        let info = el(INFO, &uint_el(TIMESTAMP_SCALE, 1_000_000));
        let tags = el(
            TAGS,
            &el(
                TAG,
                &[
                    el(TARGETS, &uint_el(TAG_TRACK_UID, 103)),
                    el(
                        SIMPLE_TAG,
                        &[
                            el(TAG_NAME, b"NUMBER_OF_FRAMES"),
                            el(TAG_STRING, listed_frames.to_string().as_bytes()),
                        ]
                        .concat(),
                    ),
                ]
                .concat(),
            ),
        );
        // Clusters: (timestamp, blocks); the video block starts each one.
        let video = |timecode: i16| {
            let mut block = vec![0x81];
            block.extend(timecode.to_be_bytes());
            block.push(0x80);
            block.extend([0u8; 300]);
            el(SIMPLE_BLOCK, &block)
        };
        let clusters = [
            (
                500u64,
                vec![
                    (None, video(20)),
                    (
                        Some((3, 1000)),
                        el(BLOCK_GROUP, &block_group(3, 500, 800, &zlib(b"First"))),
                    ),
                    (
                        Some((4, 1200)),
                        el(BLOCK_GROUP, &block_group(4, 700, 900, b"du")),
                    ),
                ],
            ),
            (
                5000u64,
                vec![
                    (None, video(0)),
                    (
                        Some((3, 6000)),
                        el(BLOCK_GROUP, &block_group(3, 1000, 500, &zlib(b"Second"))),
                    ),
                ],
            ),
        ];

        // Layout: EBML header, Segment { Info, Tracks, Tags, Cues, Clusters }.
        // The Cues are sized before the cluster positions are known, so they
        // use fixed-width numbers.
        let head = [&info[..], &tracks, &tags].concat();
        let cue_count: usize = clusters
            .iter()
            .map(|(_, b)| b.iter().filter(|(c, _)| c.is_some()).count())
            .sum();
        let cue_point = |time: u64, track: u64, cluster: u64, relative: u64| {
            let positions = [
                el(CUE_TRACK, &track.to_be_bytes()),
                el(CUE_CLUSTER_POSITION, &cluster.to_be_bytes()),
                el(CUE_RELATIVE_POSITION, &relative.to_be_bytes()),
            ]
            .concat();
            el(
                CUE_POINT,
                &[
                    el(CUE_TIME, &time.to_be_bytes()),
                    el(CUE_TRACK_POSITIONS, &positions),
                ]
                .concat(),
            )
        };
        let cues_length = el(CUES, &vec![0u8; cue_count * cue_point(0, 0, 0, 0).len()]).len();
        let mut body = head.clone();
        let mut points = Vec::new();
        let mut cluster_data = Vec::new();
        let mut position = (head.len() + cues_length) as u64;
        for (time, blocks) in &clusters {
            let mut content = uint_el(CLUSTER_TIMESTAMP, *time);
            for (cue, block) in blocks {
                if let Some((track, block_time)) = cue {
                    points.push(cue_point(
                        *block_time,
                        *track,
                        position,
                        content.len() as u64,
                    ));
                }
                content.extend_from_slice(block);
            }
            let cluster = sized(CLUSTER, &content, 4);
            position += cluster.len() as u64;
            cluster_data.extend(cluster);
        }
        body.extend(el(CUES, &points.concat()));
        assert_eq!(body.len(), head.len() + cues_length);
        body.extend(cluster_data);
        let ebml = el(EBML_HEADER, &el(0x4282, b"matroska"));
        [ebml, sized(SEGMENT, &body, 8)].concat()
    }

    fn write(data: &[u8]) -> (tempfile::NamedTempFile, File) {
        let mut temp = tempfile::NamedTempFile::new().unwrap();
        temp.write_all(data).unwrap();
        let file = File::open(temp.path()).unwrap();
        (temp, file)
    }

    #[test]
    fn reads_subtitles_through_the_cues() {
        let data = sample(2);
        let (_temp, mut file) = write(&data);
        let length = data.len() as u64;
        let layout = Layout::read(&mut file, length).unwrap();
        assert_eq!(layout.scale, 1_000_000);
        assert_eq!(layout.start(&mut file, length).unwrap(), 520);

        // ffmpeg skips the button track, so the subtitles are streams 1, 2.
        let streams = stream_indexes(&layout.tracks);
        let numbers: Vec<(i64, u64)> = streams.iter().map(|(i, t)| (*i, t.number)).collect();
        assert_eq!(numbers, vec![(0, 1), (1, 3), (2, 4)]);
        assert_eq!(text_codec(streams[1].1), Some("subrip"));
        assert_eq!(text_codec(streams[0].1), None);

        let tracks: Vec<&Track> = streams[1..].iter().map(|(_, t)| *t).collect();
        let mut found = Vec::new();
        read_indexed(&mut file, length, &layout, &tracks, 0, |block| {
            found.push((
                block.track,
                block.time,
                block.duration,
                String::from_utf8(block.data).unwrap(),
            ));
        })
        .unwrap();
        assert_eq!(
            found,
            vec![
                (3, 1000, Some(800), "First".to_string()),
                (4, 1200, Some(900), "Hej du".to_string()),
                (3, 6000, Some(500), "Second".to_string()),
            ]
        );

        // Starting further in wraps round to the start.
        let mut order = Vec::new();
        read_indexed(&mut file, length, &layout, &tracks, 5000, |block| {
            order.push(block.time)
        })
        .unwrap();
        assert_eq!(order, vec![6000, 1000, 1200]);
    }

    #[test]
    fn refuses_cues_that_miss_blocks() {
        let data = sample(3);
        let (_temp, mut file) = write(&data);
        let length = data.len() as u64;
        let layout = Layout::read(&mut file, length).unwrap();
        let streams = stream_indexes(&layout.tracks);
        let err = read_indexed(&mut file, length, &layout, &[streams[1].1], 0, |_| {
            panic!("nothing is read")
        })
        .unwrap_err();
        assert!(
            err.to_string().contains("list 2 of track 3's 3 blocks"),
            "{err:#}"
        );
    }

    #[tokio::test]
    async fn parses_a_stream() {
        let tracks = el(
            TRACKS,
            &track(
                1,
                TRACK_TYPE_SUBTITLE,
                "S_TEXT/ASS",
                &el(CODEC_PRIVATE, b"[Script Info]"),
            ),
        );
        let cluster = |time: u64, timecode: i16, text: &[u8]| {
            [
                CLUSTER.to_be_bytes().to_vec(),
                vec![0xFF],
                uint_el(CLUSTER_TIMESTAMP, time),
                el(BLOCK_GROUP, &block_group(1, timecode, 1500, text)),
            ]
            .concat()
        };
        let stream = [
            el(EBML_HEADER, &el(0x4282, b"matroska")),
            SEGMENT.to_be_bytes().to_vec(),
            vec![0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
            el(INFO, &uint_el(TIMESTAMP_SCALE, 1_000_000)),
            tracks,
            el(0xEC, &[0; 10]),
            cluster(1000, 20, b"0,0,Default,,0,0,0,,One"),
            cluster(9000, -5, b"1,0,Default,,0,0,0,,Two"),
        ]
        .concat();
        let mut reader = StreamReader::new(&stream[..]);
        let Some(Item::Tracks(tracks)) = reader.next().await.unwrap() else {
            panic!("tracks first")
        };
        assert_eq!(tracks[0].private.as_deref(), Some(&b"[Script Info]"[..]));
        let mut blocks = Vec::new();
        while let Some(item) = reader.next().await.unwrap() {
            let Item::Block {
                track,
                time,
                duration,
                data,
            } = item
            else {
                panic!("only blocks follow")
            };
            blocks.push((track, time, duration, data));
        }
        assert_eq!(
            blocks,
            vec![
                (1, 1020, Some(1500), b"0,0,Default,,0,0,0,,One".to_vec()),
                (1, 8995, Some(1500), b"1,0,Default,,0,0,0,,Two".to_vec()),
            ]
        );
        // A stream cut off inside an element is an error, not the end.
        let mut reader = StreamReader::new(&stream[..stream.len() - 3]);
        let mut result = Ok(None);
        for _ in 0..4 {
            result = reader.next().await;
            if result.is_err() {
                break;
            }
        }
        assert!(result.is_err());
    }
}
