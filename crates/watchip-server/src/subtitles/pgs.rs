//! Blu-ray PGS subtitle files (`.sup`).
//!
//! ffmpeg can't reliably seek in a `.sup` file: it may start after the
//! subtitle that is on screen at the seek point, or give up and show none.
//! Reading the whole file instead means rendering every earlier subtitle,
//! which takes seconds deep into a film. So before each transcode the file
//! is cut to start at the last complete subtitle before the start position.

/// Timestamps in PGS are in 90 kHz ticks.
const TICKS_PER_SECOND: f64 = 90_000.0;
/// "PG", presentation and decoding timestamps, segment type, payload size.
const HEADER_LEN: usize = 13;
const PRESENTATION_COMPOSITION: u8 = 0x16;
const END_OF_DISPLAY_SET: u8 = 0x80;

/// A display set: the segments that make up one screen update.
struct DisplaySet {
    offset: usize,
    pts: u64,
    /// Epoch starts and acquisition points carry everything needed to draw
    /// them; normal updates depend on earlier display sets.
    self_contained: bool,
}

fn display_sets(data: &[u8]) -> Option<Vec<DisplaySet>> {
    let mut sets = Vec::new();
    let mut current: Option<DisplaySet> = None;
    let mut offset = 0;
    while offset < data.len() {
        let header = data.get(offset..offset + HEADER_LEN)?;
        if &header[..2] != b"PG" {
            return None;
        }
        let pts = u32::from_be_bytes(header[2..6].try_into().ok()?) as u64;
        let kind = header[10];
        let size = u16::from_be_bytes([header[11], header[12]]) as usize;
        let payload = data.get(offset + HEADER_LEN..offset + HEADER_LEN + size)?;
        if kind == PRESENTATION_COMPOSITION && current.is_none() {
            // Width, height, frame rate, composition number, then state.
            let state = *payload.get(7)?;
            current = Some(DisplaySet {
                offset,
                pts,
                self_contained: state & 0xC0 != 0,
            });
        }
        if kind == END_OF_DISPLAY_SET
            && let Some(set) = current.take()
        {
            sets.push(set);
        }
        offset += HEADER_LEN + size;
    }
    Some(sets)
}

/// The part of a `.sup` file needed to show subtitles from `start_secs` on,
/// with timestamps unchanged. Anything that doesn't parse as PGS is
/// returned whole.
pub fn from_position(data: &[u8], start_secs: f64) -> &[u8] {
    let Some(sets) = display_sets(data) else {
        return data;
    };
    let start = (start_secs.max(0.0) * TICKS_PER_SECOND) as u64;
    sets.iter()
        .rev()
        .find(|set| set.self_contained && set.pts <= start)
        .map_or(data, |set| &data[set.offset..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(out: &mut Vec<u8>, seconds: u64, kind: u8, payload: &[u8]) {
        out.extend(b"PG");
        out.extend(((seconds * 90_000) as u32).to_be_bytes());
        out.extend(0u32.to_be_bytes());
        out.push(kind);
        out.extend((payload.len() as u16).to_be_bytes());
        out.extend(payload);
    }

    /// One display set: a composition (with its state) and an end segment.
    fn set(out: &mut Vec<u8>, seconds: u64, state: u8) -> usize {
        let offset = out.len();
        segment(
            out,
            seconds,
            0x16,
            &[0, 1, 0, 1, 0x10, 0, 0, state, 0, 0, 0],
        );
        segment(out, seconds, 0x80, &[]);
        offset
    }

    #[test]
    fn starts_at_the_subtitle_on_screen() {
        let mut data = Vec::new();
        set(&mut data, 2, 0x80);
        set(&mut data, 4, 0x00);
        let third = set(&mut data, 10, 0x80);
        set(&mut data, 12, 0x00);
        let fifth = set(&mut data, 25, 0x40);
        set(&mut data, 28, 0x00);

        assert_eq!(from_position(&data, 0.0).len(), data.len());
        assert_eq!(from_position(&data, 1.0).len(), data.len());
        // At 11 s the subtitle from 10 s is showing.
        assert_eq!(from_position(&data, 11.0), &data[third..]);
        assert_eq!(from_position(&data, 20.0), &data[third..]);
        assert_eq!(from_position(&data, 26.0), &data[fifth..]);
        assert_eq!(from_position(&data, 99.0), &data[fifth..]);
    }

    #[test]
    fn leaves_other_files_alone() {
        let junk = b"not a subtitle file at all".to_vec();
        assert_eq!(from_position(&junk, 30.0), &junk[..]);
        let mut truncated = Vec::new();
        set(&mut truncated, 2, 0x80);
        truncated.truncate(truncated.len() - 3);
        assert_eq!(from_position(&truncated, 30.0), &truncated[..]);
    }
}
