//! Checking that a release really comes from Watchip.
//!
//! Each release has `SHA256SUMS.txt`, listing the SHA-256 of every download,
//! and `SHA256SUMS.txt.minisig`, a [minisign](https://jedisct1.github.io/minisign/)
//! signature of that file made by the release workflow. Watchip installs a
//! download only when the signature matches one of the public keys below and
//! the download matches its checksum, so neither a changed file on GitHub nor
//! a GitHub account taken over without the signing key can push code to
//! servers.

use minisign_verify::{PublicKey, Signature};
use semver::Version;
use sha2::{Digest, Sha256};

/// Public keys that sign Watchip releases, in base64: minisign 2 SLH-DSA keys
/// ("U0...") or Ed25519 ones ("RW..."). The release workflow signs with the
/// secret key in the `MINISIGN_SECRET_KEY` repository secret; see
/// CONTRIBUTING.md. Add a new key here before releasing with it, and keep the
/// old one for as long as servers may still update from a release signed
/// with it.
const RELEASE_KEYS: &[&str] = &[
    // Made 2026-12-22 with minisign 2.
    "U0w0lYKZy8TJk1EnWylJCKbQgWHnge5l2UEYs0l1CTqbINhg6NHp+cRu",
];

/// The keys this build trusts.
pub fn release_keys() -> Vec<PublicKey> {
    RELEASE_KEYS
        .iter()
        .map(|key| PublicKey::from_base64(key).expect("release key in verify.rs is malformed"))
        .collect()
}

/// The trusted comment the release workflow signs along with the checksums,
/// so a signature for one version can't be passed off as another's.
pub fn trusted_comment(version: &Version) -> String {
    format!("watchip {version}")
}

/// Checks the signature of a release's `SHA256SUMS.txt`.
pub fn verify_checksums(
    sums: &[u8],
    signature: &str,
    keys: &[PublicKey],
    version: &Version,
) -> Result<(), String> {
    if keys.is_empty() {
        return Err("this copy of Watchip has no key to check releases with".into());
    }
    let signature = Signature::decode(signature)
        .map_err(|_| "the release's signature file is damaged".to_string())?;
    if !keys
        .iter()
        .any(|key| key.verify(sums, &signature, false).is_ok())
    {
        return Err(
            "the release's checksums aren't signed with Watchip's release key. If the \
             release was published in the last few minutes, try again later"
                .into(),
        );
    }
    let expected = trusted_comment(version);
    if signature.trusted_comment() != expected {
        return Err(format!(
            "the release's signature is for {:?}, not {expected:?}",
            signature.trusted_comment()
        ));
    }
    Ok(())
}

/// The checksum of `file` in a `sha256sum` listing.
pub fn checksum_for(sums: &str, file: &str) -> Option<[u8; 32]> {
    sums.lines().find_map(|line| {
        let (hash, name) = line.trim_end().split_once(char::is_whitespace)?;
        // `sha256sum` marks files read in binary mode with '*'.
        let name = name.trim_start();
        let name = name.strip_prefix('*').unwrap_or(name);
        if name != file {
            return None;
        }
        let mut digest = [0u8; 32];
        hex::decode_to_slice(hash, &mut digest).ok()?;
        Some(digest)
    })
}

/// Hashes data as it's downloaded.
#[derive(Default)]
pub struct Hasher(Sha256);

impl Hasher {
    pub fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }

    pub fn finish(self) -> [u8; 32] {
        self.0.finalize().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_keys_parse() {
        assert_eq!(release_keys().len(), RELEASE_KEYS.len());
    }

    #[test]
    fn finds_checksums() {
        let sums = "\
0000000000000000000000000000000000000000000000000000000000000001  watchip-0.2.0-x86_64-unknown-linux-gnu.tar.gz
00000000000000000000000000000000000000000000000000000000000000ff *watchip-0.2.0-x86_64-pc-windows-msvc.zip
";
        let linux = checksum_for(sums, "watchip-0.2.0-x86_64-unknown-linux-gnu.tar.gz").unwrap();
        assert_eq!(linux[31], 1);
        let windows = checksum_for(sums, "watchip-0.2.0-x86_64-pc-windows-msvc.zip").unwrap();
        assert_eq!(windows[31], 0xff);
        assert!(checksum_for(sums, "watchip-0.2.0-aarch64-apple-darwin.tar.gz").is_none());
        assert!(checksum_for("nonsense  file.zip", "file.zip").is_none());
    }

    #[test]
    fn no_keys_means_no_install() {
        let version = Version::new(0, 2, 0);
        let err = verify_checksums(b"x", "", &[], &version).unwrap_err();
        assert!(err.contains("no key"), "{err}");
    }

    // A signature made with minisign's own test key (from minisign-verify's
    // documentation), over the text "test".
    const TEST_KEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    const TEST_SIGNATURE: &str = "untrusted comment: signature from minisign secret key
RUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=
trusted comment: timestamp:1633700835\tfile:test\tprehashed
wLMDjy9FLAuxZ3q4NlEvkgtyhrr0gtTu6KC4KBJdITbbOeAi1zBIYo0v4iTgt8jJpIidRJnp94ABQkJAgAooBQ==
";

    #[test]
    fn checks_signature_and_version() {
        let key = PublicKey::from_base64(TEST_KEY).unwrap();
        let version = Version::new(0, 2, 0);
        // The signature is good, but it wasn't made for a Watchip release.
        let err = verify_checksums(
            b"test",
            TEST_SIGNATURE,
            std::slice::from_ref(&key),
            &version,
        )
        .unwrap_err();
        assert!(err.contains("not \"watchip 0.2.0\""), "{err}");
        // Changed checksums.
        let err = verify_checksums(b"tesT", TEST_SIGNATURE, &[key], &version).unwrap_err();
        assert!(err.contains("aren't signed"), "{err}");
        // Garbage.
        let err = verify_checksums(
            b"test",
            "nonsense",
            &[PublicKey::from_base64(TEST_KEY).unwrap()],
            &version,
        )
        .unwrap_err();
        assert!(err.contains("damaged"), "{err}");
    }

    // Minisign 2 makes post-quantum SLH-DSA keys by default (public keys
    // start with "U0"). These files were made with minisign 2.0.1 the way
    // sign.sh does it, with a throwaway key.
    const SLH_DSA_KEY: &str = include_str!("testdata/slh-dsa.pub");
    const SLH_DSA_SUMS: &[u8] = include_bytes!("testdata/SHA256SUMS.txt");
    const SLH_DSA_SIGNATURE: &str = include_str!("testdata/SHA256SUMS.txt.minisig");

    #[test]
    fn accepts_minisign_2_keys() {
        let keys = [
            PublicKey::from_base64(TEST_KEY).unwrap(),
            PublicKey::from_base64(SLH_DSA_KEY).unwrap(),
        ];
        let version = Version::new(0, 2, 0);
        verify_checksums(SLH_DSA_SUMS, SLH_DSA_SIGNATURE, &keys, &version).unwrap();

        let err = verify_checksums(
            SLH_DSA_SUMS,
            SLH_DSA_SIGNATURE,
            &keys,
            &Version::new(0, 2, 1),
        )
        .unwrap_err();
        assert!(err.contains("is for \"watchip 0.2.0\""), "{err}");

        let mut changed = SLH_DSA_SUMS.to_vec();
        changed[63] = b'2';
        let err = verify_checksums(&changed, SLH_DSA_SIGNATURE, &keys, &version).unwrap_err();
        assert!(err.contains("aren't signed"), "{err}");

        // Only the Ed25519 key.
        let err =
            verify_checksums(SLH_DSA_SUMS, SLH_DSA_SIGNATURE, &keys[..1], &version).unwrap_err();
        assert!(err.contains("aren't signed"), "{err}");
    }
}
