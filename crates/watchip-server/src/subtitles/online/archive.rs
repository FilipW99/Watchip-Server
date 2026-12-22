//! Reading subtitle files out of the ZIP archives some sites serve.
//!
//! Only what subtitle archives use: stored or deflated entries listed in
//! the central directory. Sizes are capped, so a hostile archive can't make
//! the server allocate much.

use anyhow::{Context, bail};

const END_OF_CENTRAL_DIRECTORY: u32 = 0x0605_4b50;
const CENTRAL_FILE_HEADER: u32 = 0x0201_4b50;
const LOCAL_FILE_HEADER: u32 = 0x0403_4b50;
/// Largest entry that is unpacked; subtitle files are far smaller.
const MAX_ENTRY_SIZE: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    method: u16,
    compressed_size: usize,
    local_offset: usize,
}

fn u16_at(data: &[u8], at: usize) -> anyhow::Result<u16> {
    let bytes = data.get(at..at + 2).context("truncated ZIP archive")?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn u32_at(data: &[u8], at: usize) -> anyhow::Result<u32> {
    let bytes = data.get(at..at + 4).context("truncated ZIP archive")?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// Whether the data looks like a ZIP archive.
pub fn is_zip(data: &[u8]) -> bool {
    data.starts_with(b"PK\x03\x04") || data.starts_with(b"PK\x05\x06")
}

/// Lists the files in an archive.
pub fn entries(data: &[u8]) -> anyhow::Result<Vec<Entry>> {
    // The end record sits in the last 22 bytes plus an optional comment.
    let search_from = data.len().saturating_sub(22 + 65_535);
    let end = (search_from..data.len().saturating_sub(21))
        .rev()
        .find(|&at| u32_at(data, at).ok() == Some(END_OF_CENTRAL_DIRECTORY))
        .context("not a ZIP archive")?;
    let count = u16_at(data, end + 10)? as usize;
    let mut at = u32_at(data, end + 16)? as usize;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        if u32_at(data, at)? != CENTRAL_FILE_HEADER {
            bail!("damaged ZIP archive");
        }
        let method = u16_at(data, at + 10)?;
        let compressed_size = u32_at(data, at + 20)? as usize;
        let name_len = u16_at(data, at + 28)? as usize;
        let extra_len = u16_at(data, at + 30)? as usize;
        let comment_len = u16_at(data, at + 32)? as usize;
        let local_offset = u32_at(data, at + 42)? as usize;
        let name_bytes = data
            .get(at + 46..at + 46 + name_len)
            .context("truncated ZIP archive")?;
        entries.push(Entry {
            name: String::from_utf8_lossy(name_bytes).into_owned(),
            method,
            compressed_size,
            local_offset,
        });
        at += 46 + name_len + extra_len + comment_len;
    }
    Ok(entries)
}

/// Unpacks one entry.
pub fn read(data: &[u8], entry: &Entry) -> anyhow::Result<Vec<u8>> {
    let at = entry.local_offset;
    if u32_at(data, at)? != LOCAL_FILE_HEADER {
        bail!("damaged ZIP archive");
    }
    let name_len = u16_at(data, at + 26)? as usize;
    let extra_len = u16_at(data, at + 28)? as usize;
    let start = at + 30 + name_len + extra_len;
    let packed = data
        .get(start..start + entry.compressed_size)
        .context("truncated ZIP archive")?;
    match entry.method {
        0 if packed.len() <= MAX_ENTRY_SIZE => Ok(packed.to_vec()),
        8 => miniz_oxide::inflate::decompress_to_vec_with_limit(packed, MAX_ENTRY_SIZE)
            .map_err(|err| anyhow::anyhow!("unpacking {}: {err}", entry.name)),
        0 => bail!("{} is too large", entry.name),
        other => bail!(
            "{} uses an unsupported compression method ({other})",
            entry.name
        ),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Builds an archive; `deflate` compresses the entries.
    pub fn build(files: &[(&str, &[u8])], deflate: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, content) in files {
            let packed = if deflate {
                miniz_oxide::deflate::compress_to_vec(content, 6)
            } else {
                content.to_vec()
            };
            let method: u16 = if deflate { 8 } else { 0 };
            let offset = out.len() as u32;
            out.extend(LOCAL_FILE_HEADER.to_le_bytes());
            out.extend([20, 0, 0, 0]);
            out.extend(method.to_le_bytes());
            out.extend([0; 8]); // time, date, crc (not checked)
            out.extend((packed.len() as u32).to_le_bytes());
            out.extend((content.len() as u32).to_le_bytes());
            out.extend((name.len() as u16).to_le_bytes());
            out.extend(0u16.to_le_bytes());
            out.extend(name.as_bytes());
            out.extend(&packed);

            central.extend(CENTRAL_FILE_HEADER.to_le_bytes());
            central.extend([20, 0, 20, 0, 0, 0]);
            central.extend(method.to_le_bytes());
            central.extend([0; 8]);
            central.extend((packed.len() as u32).to_le_bytes());
            central.extend((content.len() as u32).to_le_bytes());
            central.extend((name.len() as u16).to_le_bytes());
            central.extend([0; 12]); // extra, comment, disk, attributes
            central.extend(offset.to_le_bytes());
            central.extend(name.as_bytes());
        }
        let central_offset = out.len() as u32;
        out.extend(&central);
        out.extend(END_OF_CENTRAL_DIRECTORY.to_le_bytes());
        out.extend([0; 4]);
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((central.len() as u32).to_le_bytes());
        out.extend(central_offset.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out
    }

    #[test]
    fn reads_stored_and_deflated_entries() {
        let srt = b"1\n00:00:01,000 --> 00:00:02,000\nHej\n".repeat(20);
        for deflate in [false, true] {
            let zip = build(&[("readme.txt", b"hello"), ("Movie.sv.srt", &srt)], deflate);
            assert!(is_zip(&zip));
            let list = entries(&zip).unwrap();
            assert_eq!(list.len(), 2);
            assert_eq!(list[1].name, "Movie.sv.srt");
            assert_eq!(read(&zip, &list[1]).unwrap(), srt);
            assert_eq!(read(&zip, &list[0]).unwrap(), b"hello");
        }
    }

    #[test]
    fn rejects_other_data() {
        assert!(!is_zip(b"1\n00:00:01,000 --> 00:00:02,000\n"));
        assert!(entries(b"not an archive").is_err());
        let mut zip = build(&[("a.srt", b"text")], false);
        zip.truncate(zip.len() - 30);
        assert!(entries(&zip).is_err());
    }
}
