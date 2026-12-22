//! Reading EBML, the binary format Matroska and WebM files are made of:
//! elements with a variable-length ID and size, nested inside each other.

use std::io::{Read, Seek, SeekFrom};

use anyhow::{Context, Result, bail, ensure};

/// An element's ID and size, read from its first bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// The ID with its length marker kept, as specifications write it.
    pub id: u32,
    /// None for "unknown size", which live streams and pipes use.
    pub size: Option<u64>,
    /// Bytes taken by the ID and the size together.
    pub length: u64,
}

/// A variable-length integer: 1 to 8 bytes, with the length marker removed.
/// Returns the value, its length, and whether all value bits were set (which
/// means "unknown" for element sizes). None when `data` is too short.
fn vint(data: &[u8]) -> Result<Option<(u64, usize, bool)>> {
    let Some(&first) = data.first() else {
        return Ok(None);
    };
    let length = first.leading_zeros() as usize + 1;
    ensure!(length <= 8, "invalid variable-length integer");
    if data.len() < length {
        return Ok(None);
    }
    let marker_mask = if length == 8 { 0 } else { 0xFFu8 >> length };
    let value = data[1..length]
        .iter()
        .fold((first & marker_mask) as u64, |v, &b| (v << 8) | b as u64);
    let all_ones = value == (1u64 << (7 * length)) - 1;
    Ok(Some((value, length, all_ones)))
}

/// Parses the header at the start of `data`; None when more bytes are
/// needed to tell.
pub fn parse_header(data: &[u8]) -> Result<Option<Header>> {
    let Some(&first) = data.first() else {
        return Ok(None);
    };
    let id_length = first.leading_zeros() as usize + 1;
    ensure!(id_length <= 4, "invalid element ID");
    if data.len() < id_length {
        return Ok(None);
    }
    let id = data[1..id_length]
        .iter()
        .fold(first as u32, |id, &b| (id << 8) | b as u32);
    let Some((size, size_length, unknown)) = vint(&data[id_length..])? else {
        return Ok(None);
    };
    Ok(Some(Header {
        id,
        size: (!unknown).then_some(size),
        length: (id_length + size_length) as u64,
    }))
}

/// Reads the header of the element at `position`.
pub fn header_at<R: Read + Seek>(reader: &mut R, position: u64) -> Result<Header> {
    reader.seek(SeekFrom::Start(position))?;
    let mut buffer = [0u8; 12];
    let mut filled = 0;
    loop {
        if let Some(header) = parse_header(&buffer[..filled])? {
            return Ok(header);
        }
        if filled == buffer.len() {
            bail!("invalid element header");
        }
        let read = reader.read(&mut buffer[filled..])?;
        if read == 0 {
            bail!("the file ends inside an element header");
        }
        filled += read;
    }
}

/// Reads `length` bytes at `position`, refusing implausibly large elements.
pub fn read_at<R: Read + Seek>(reader: &mut R, position: u64, length: u64) -> Result<Vec<u8>> {
    const LIMIT: u64 = 256 * 1024 * 1024;
    ensure!(length <= LIMIT, "element of {length} bytes is too large");
    reader.seek(SeekFrom::Start(position))?;
    let mut data = vec![0; length as usize];
    reader
        .read_exact(&mut data)
        .context("the file ends inside an element")?;
    Ok(data)
}

/// The children of a master element held in memory: (ID, contents).
pub fn children(mut data: &[u8]) -> impl Iterator<Item = Result<(u32, &[u8])>> {
    std::iter::from_fn(move || {
        if data.is_empty() {
            return None;
        }
        let parsed = (|| {
            let header = parse_header(data)?.context("element header runs past its parent")?;
            let size = header.size.context("element of unknown size")?;
            let end = header
                .length
                .checked_add(size)
                .context("element too large")?;
            ensure!(end <= data.len() as u64, "element runs past its parent");
            Ok((header.id, header.length as usize, end as usize))
        })();
        match parsed {
            Ok((id, start, end)) => {
                let body = &data[start..end];
                data = &data[end..];
                Some(Ok((id, body)))
            }
            Err(err) => {
                data = &[];
                Some(Err(err))
            }
        }
    })
}

/// An unsigned integer element.
pub fn uint(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0, |value, &b| (value << 8) | b as u64)
}

/// A string element, which may be padded with zero bytes.
pub fn string(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// A Block's track number, a variable-length integer: value and length.
pub fn track_number(data: &[u8]) -> Result<(u64, usize)> {
    let (value, length, _) = vint(data)?.context("block is too short")?;
    Ok((value, length))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headers() {
        // Segment, size 0x0123 in two bytes.
        let data = [0x18, 0x53, 0x80, 0x67, 0x41, 0x23, 0xFF];
        let header = parse_header(&data).unwrap().unwrap();
        assert_eq!(header.id, 0x1853_8067);
        assert_eq!(header.size, Some(0x123));
        assert_eq!(header.length, 6);
        // Unknown size.
        let header = parse_header(&[0x1F, 0x43, 0xB6, 0x75, 0xFF])
            .unwrap()
            .unwrap();
        assert_eq!(header.size, None);
        let header = parse_header(&[0xA3, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF])
            .unwrap()
            .unwrap();
        assert_eq!(header.size, None, "8-byte unknown size");
        // Not enough bytes yet.
        assert_eq!(parse_header(&[0x18, 0x53]).unwrap(), None);
        assert_eq!(parse_header(&[0xA3, 0x40]).unwrap(), None);
        assert!(parse_header(&[0x00, 0x81]).is_err());
    }

    #[test]
    fn walks_children() {
        let data = [0xE7, 0x81, 0x05, 0xA3, 0x82, 0x81, 0x00];
        let found: Vec<_> = children(&data).map(Result::unwrap).collect();
        assert_eq!(found, vec![(0xE7, &[5u8][..]), (0xA3, &[0x81, 0x00][..])]);
        assert_eq!(uint(found[0].1), 5);
        assert!(children(&[0xE7, 0x85, 0x05]).next().unwrap().is_err());
        assert_eq!(string(b"S_TEXT/UTF8\0\0"), "S_TEXT/UTF8");
    }
}
