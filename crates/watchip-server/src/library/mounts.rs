//! Which filesystem a library folder is on. Change events only report
//! changes made through this computer, so on network shares (and folders
//! shared into a virtual machine, as Docker Desktop and WSL do) changes made
//! elsewhere have to be found by looking.

use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filesystem {
    /// The filesystem type, e.g. "ext4", "nfs4" or "smbfs".
    pub kind: String,
    /// Stored on another computer, or shared from outside a virtual machine.
    pub remote: bool,
}

/// The filesystem `path` is on, when it can be found out.
pub fn filesystem(path: &Path) -> Option<Filesystem> {
    detect(path)
}

#[cfg(target_os = "linux")]
fn detect(path: &Path) -> Option<Filesystem> {
    let mountinfo = std::fs::read_to_string("/proc/self/mountinfo").ok()?;
    let kind = mount_type(&mountinfo, path)?;
    Some(Filesystem {
        remote: is_remote_type(&kind),
        kind,
    })
}

#[cfg(target_os = "macos")]
fn detect(path: &Path) -> Option<Filesystem> {
    // statfs flags local volumes; network shares (smbfs, nfs, afpfs,
    // webdav) and most FUSE mounts aren't.
    const MNT_LOCAL: u32 = 0x0000_1000;
    let stat = rustix::fs::statfs(path).ok()?;
    let kind: String = stat
        .f_fstypename
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| *c as u8 as char)
        .collect();
    Some(Filesystem {
        remote: stat.f_flags & MNT_LOCAL == 0,
        kind,
    })
}

#[cfg(windows)]
fn detect(path: &Path) -> Option<Filesystem> {
    use std::path::{Component, Prefix};
    // Shares opened by their \\server\share path. (Change events do arrive
    // from most SMB servers on Windows, but checking as well costs little.)
    match path.components().next() {
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..)) =>
        {
            Some(Filesystem {
                kind: "smb".to_string(),
                remote: true,
            })
        }
        _ => None,
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn detect(_path: &Path) -> Option<Filesystem> {
    None
}

/// Filesystems whose files can change without this computer's kernel
/// knowing: network filesystems, and folders shared into a virtual machine
/// (WSL and Docker Desktop's file sharing).
const REMOTE_TYPES: &[&str] = &[
    "nfs",
    "nfs4",
    "cifs",
    "smb3",
    "smbfs",
    "ncpfs",
    "afs",
    "coda",
    "ceph",
    "glusterfs",
    "lustre",
    "gpfs",
    "beegfs",
    "orangefs",
    "davfs",
    "9p",
    "drvfs",
    "virtiofs",
    "fakeowner",
    "vboxsf",
    "prl_fs",
    "vmhgfs",
];

/// FUSE filesystems that show files stored elsewhere (`fuse.<name>`).
/// Others, such as mergerfs and Unraid's shfs, pool local disks and report
/// changes made through them.
const REMOTE_FUSE_TYPES: &[&str] = &[
    "sshfs",
    "rclone",
    "s3fs",
    "gcsfuse",
    "goofys",
    "blobfuse",
    "blobfuse2",
    "davfs",
    "curlftpfs",
    "smbnetfs",
    "glusterfs",
    "ceph-fuse",
    "juicefs",
    "seaweedfs",
    "grpcfuse",
    "vmhgfs-fuse",
    "onedriver",
    "google-drive-ocamlfuse",
    "mountpoint-s3",
];

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn is_remote_type(kind: &str) -> bool {
    REMOTE_TYPES.contains(&kind)
        || kind
            .strip_prefix("fuse.")
            .is_some_and(|name| REMOTE_FUSE_TYPES.contains(&name))
}

/// The type of the filesystem mounted closest above `path`, from the text of
/// `/proc/self/mountinfo`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn mount_type(mountinfo: &str, path: &Path) -> Option<String> {
    let mut best: Option<(usize, &str)> = None;
    for line in mountinfo.lines() {
        // "36 35 98:0 /root /mount/point options [optional...] - type source options"
        let Some((mount, filesystem)) = line.split_once(" - ") else {
            continue;
        };
        let (Some(mount_point), Some(kind)) =
            (mount.split(' ').nth(4), filesystem.split(' ').next())
        else {
            continue;
        };
        let mount_point = unescape(mount_point);
        let mount_point = Path::new(&mount_point);
        if !path.starts_with(mount_point) {
            continue;
        }
        let depth = mount_point.components().count();
        // A later mount on the same point hides the earlier one.
        if best.is_none_or(|(best_depth, _)| depth >= best_depth) {
            best = Some((depth, kind));
        }
    }
    best.map(|(_, kind)| kind.to_string())
}

/// Undoes mountinfo's octal escapes (`\040` for a space).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let octal = bytes
            .get(i + 1..i + 4)
            .filter(|digits| bytes[i] == b'\\' && digits.iter().all(|b| (b'0'..=b'7').contains(b)))
            .map(|digits| {
                digits
                    .iter()
                    .fold(0u32, |value, b| value * 8 + u32::from(b - b'0'))
            })
            .and_then(|value| u8::try_from(value).ok());
        if let Some(value) = octal {
            out.push(value);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOUNTINFO: &str = "\
22 1 259:2 / / rw,relatime shared:1 - ext4 /dev/nvme0n1p2 rw
30 22 0:26 / /proc rw,nosuid shared:5 - proc proc rw
41 22 0:40 / /mnt/nas rw,relatime shared:20 - nfs4 nas:/volume1/media rw,vers=4.2
42 41 0:41 / /mnt/nas/fast rw,relatime shared:21 - ext4 /dev/sdb1 rw
43 22 0:42 / /mnt/My\\040Share rw,relatime shared:22 - cifs //nas/share rw
44 22 0:43 / /mnt/pool rw,relatime shared:23 - fuse.mergerfs disk1:disk2 rw
45 22 0:44 / /mnt/cloud rw,relatime shared:24 - fuse.rclone gdrive: rw
46 22 0:45 / /media rw,relatime - ext4 /dev/sdc1 rw
47 22 0:46 / /media rw,relatime - nfs nas:/media rw
";

    fn kind(path: &str) -> Option<String> {
        mount_type(MOUNTINFO, Path::new(path))
    }

    #[test]
    fn finds_the_closest_mount() {
        assert_eq!(kind("/home/filip/Movies").as_deref(), Some("ext4"));
        assert_eq!(kind("/mnt/nas/Movies").as_deref(), Some("nfs4"));
        assert_eq!(kind("/mnt/nas").as_deref(), Some("nfs4"));
        assert_eq!(kind("/mnt/nas/fast/Shows").as_deref(), Some("ext4"));
        assert_eq!(kind("/mnt/nasty").as_deref(), Some("ext4"));
        assert_eq!(kind("/mnt/My Share/Movies").as_deref(), Some("cifs"));
        // The later of two mounts on the same folder is the one in use.
        assert_eq!(kind("/media/Shows").as_deref(), Some("nfs"));
    }

    #[test]
    fn tells_network_shares_from_local_disks() {
        for remote in [
            "nfs4",
            "cifs",
            "smb3",
            "9p",
            "virtiofs",
            "fuse.rclone",
            "fuse.sshfs",
        ] {
            assert!(is_remote_type(remote), "{remote}");
        }
        for local in [
            "ext4",
            "xfs",
            "btrfs",
            "zfs",
            "overlay",
            "fuse.mergerfs",
            "fuse.shfs",
            "fuseblk",
        ] {
            assert!(!is_remote_type(local), "{local}");
        }
    }

    #[test]
    fn unescapes_mount_points() {
        assert_eq!(unescape(r"/mnt/My\040Share"), "/mnt/My Share");
        assert_eq!(unescape(r"/a\134b"), r"/a\b");
        assert_eq!(unescape(r"/trailing\04"), r"/trailing\04");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn detects_the_root_filesystem() {
        let filesystem = filesystem(Path::new("/")).expect("/ is mounted");
        assert!(!filesystem.kind.is_empty());
    }
}
