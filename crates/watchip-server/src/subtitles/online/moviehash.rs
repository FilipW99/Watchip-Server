//! The OpenSubtitles "moviehash": the file size plus the sum of the first
//! and last 64 KiB as little-endian 64-bit words. Matching it finds
//! subtitles made for exactly this release, so they're in sync.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const CHUNK: u64 = 65_536;

/// Hashes a file (blocking). `None` for files OpenSubtitles doesn't hash:
/// those under 128 KiB or of 9 GB and more.
pub fn compute(path: &Path) -> std::io::Result<Option<String>> {
    let mut file = std::fs::File::open(path)?;
    let size = file.metadata()?.len();
    if size <= 2 * CHUNK || size >= 9_000_000_000 {
        return Ok(None);
    }
    let mut hash = size;
    let mut buffer = vec![0u8; CHUNK as usize];
    for offset in [0, size - CHUNK] {
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(&mut buffer)?;
        hash = add_chunk(hash, &buffer);
    }
    Ok(Some(format!("{hash:016x}")))
}

fn add_chunk(mut hash: u64, chunk: &[u8]) -> u64 {
    for word in chunk.as_chunks::<8>().0 {
        hash = hash.wrapping_add(u64::from_le_bytes(*word));
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_size_and_both_ends() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("video.mkv");
        // 200 KiB: first chunk all 1s, the middle 2s (ignored), the last
        // chunk ending in 3s.
        let mut data = vec![2u8; 200 * 1024];
        data[..CHUNK as usize].fill(1);
        let tail = data.len() - 1000;
        data[tail..].fill(3);
        std::fs::write(&path, &data).unwrap();

        let words = |bytes: &[u8]| add_chunk(0, bytes);
        let expected = (data.len() as u64)
            .wrapping_add(words(&data[..CHUNK as usize]))
            .wrapping_add(words(&data[data.len() - CHUNK as usize..]));
        assert_eq!(compute(&path).unwrap(), Some(format!("{expected:016x}")));
        assert_eq!(compute(&path).unwrap().unwrap().len(), 16);

        std::fs::write(&path, vec![0u8; 1000]).unwrap();
        assert_eq!(compute(&path).unwrap(), None, "too small to hash");
    }

    #[test]
    fn pads_to_sixteen_digits() {
        assert_eq!(format!("{:016x}", 0x101eae5380a4769u64), "0101eae5380a4769");
    }
}
