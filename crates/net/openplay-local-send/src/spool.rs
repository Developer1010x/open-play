//! Where the bytes of one send wait until the receiver has them: a folder of
//! its own with a random name, readable by its owner only, deleted when the
//! value that stands for it is dropped.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use openplay_crypto::pairing::random_hex;
use tracing::{info, warn};

/// Start of the name of every such folder, and of nothing else. The port and
/// 64 random digits follow.
const PREFIX: &str = "local-send-spool-";

/// The folder of one send. Dropping it deletes it.
pub(crate) struct Spool {
    dir: PathBuf,
}

impl Spool {
    /// Makes a new folder in `root` for the endpoint on `port`. It is an error
    /// if the name is taken.
    pub(crate) fn create(root: &Path, port: u16) -> io::Result<Self> {
        fs::create_dir_all(root)?;
        let dir = root.join(format!("{PREFIX}{port}-{}", random_hex()));
        private_dir(&dir)?;
        Ok(Self { dir })
    }

    /// Makes the file at place `index`, in a folder of its own so that two
    /// files of one name do not meet. `name` must have passed `sanitize_file_name`.
    pub(crate) fn create_file(&self, index: usize, name: &str) -> io::Result<(File, PathBuf)> {
        let folder = self.dir.join(index.to_string());
        private_dir(&folder)?;
        let path = folder.join(name);
        let mut options = fs::OpenOptions::new();
        // New or an error: never through a link, never over another file.
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        Ok((options.open(&path)?, path))
    }
}

/// A new folder for its owner only. On Windows being inside the user's profile
/// is what keeps others out, as for the token and the other private files.
fn private_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    fs::create_dir(path)
}

impl Drop for Spool {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.dir) {
            warn!(kind = ?e.kind(), "Could not delete the copies of a local send; the next start tries again");
        }
    }
}

/// All files of one send, whole. Keep it until the send is over: dropping it
/// deletes them.
pub struct SpooledFiles {
    _spool: Spool,
    paths: Vec<PathBuf>,
}

impl SpooledFiles {
    pub(crate) fn new(spool: Spool, paths: Vec<PathBuf>) -> Self {
        Self {
            _spool: spool,
            paths,
        }
    }

    /// The files, in the order they were announced.
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }
}

// By hand: the paths hold the user's file names.
impl std::fmt::Debug for SpooledFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SpooledFiles({})", self.paths.len())
    }
}

/// Deletes the folders which a run of OpenPlay that was killed left in `root`,
/// if nothing was put in them for `older_than`. Returns how many went. Only a
/// real folder (never a link) named exactly as this file names one is touched.
pub fn sweep(root: &Path, older_than: Duration) -> usize {
    sweep_if(root, older_than, |_| true)
}

/// [`sweep`] for the folders of one port, of any age. Only for who has that
/// port: another OpenPlay with another port may be using its own.
pub(crate) fn sweep_port(root: &Path, port: u16) -> usize {
    sweep_if(root, Duration::ZERO, |other| other == port)
}

fn sweep_if(root: &Path, older_than: Duration, port: impl Fn(u16) -> bool) -> usize {
    let Ok(entries) = fs::read_dir(root) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let ours = entry
            .file_name()
            .to_str()
            .and_then(|name| name.strip_prefix(PREFIX))
            .and_then(|rest| rest.split_once('-'))
            .is_some_and(|(of, random)| {
                of.parse().is_ok_and(&port) && crate::token::is_hex_64(random)
            });
        let old = || {
            fs::symlink_metadata(entry.path()).is_ok_and(|meta| {
                meta.is_dir()
                    && meta
                        .modified()
                        .is_ok_and(|at| at.elapsed().unwrap_or_default() >= older_than)
            })
        };
        if ours && old() && fs::remove_dir_all(entry.path()).is_ok() {
            removed += 1;
        }
    }
    if removed > 0 {
        info!(removed, "Deleted what earlier local sends left behind");
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn a_spool_is_private_never_overwrites_and_goes_with_its_value() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().join("not there yet");
        let spool = Spool::create(&root, 7295).unwrap();
        let (mut file, path) = spool.create_file(0, "a.txt").unwrap();
        file.write_all(b"one").unwrap();
        // The same place again is an error, and the file stays as it was.
        assert!(spool.create_file(0, "a.txt").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"one");
        // The same name at another place is another file.
        let (_, second) = spool.create_file(1, "a.txt").unwrap();
        assert_ne!(path, second);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&spool.dir), 0o700);
            assert_eq!(mode(path.parent().unwrap()), 0o700);
            assert_eq!(mode(&path), 0o600);
        }
        let files = SpooledFiles::new(spool, vec![path, second]);
        assert!(!format!("{files:?}").contains("a.txt"));
        drop(files);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_place_of_a_file_is_not_followed() {
        let root = tempfile::tempdir().unwrap();
        let outside = root.path().join("outside");
        let spool = Spool::create(root.path(), 7295).unwrap();
        fs::create_dir(spool.dir.join("0")).unwrap();
        std::os::unix::fs::symlink(&outside, spool.dir.join("0/a.txt")).unwrap();
        assert!(spool.create_file(0, "a.txt").is_err());
        assert!(!outside.exists());
    }

    #[test]
    fn the_sweep_takes_only_our_own_old_folders() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let left = root.join(format!("{PREFIX}7295-{}", random_hex()));
        fs::create_dir_all(left.join("0")).unwrap();
        fs::write(left.join("0/a.txt"), b"x").unwrap();
        let kept = [
            "local-send-token".to_string(),
            "paired-senders.json".to_string(),
            format!("{PREFIX}notes"),
            format!("x{PREFIX}7295-{}", random_hex()),
            format!("{PREFIX}{}", random_hex()),
        ];
        for name in &kept {
            fs::create_dir(root.join(name)).unwrap();
        }
        // A file with such a name is not a folder of ours.
        let file = root.join(format!("{PREFIX}7295-{}", random_hex()));
        fs::write(&file, b"x").unwrap();
        #[cfg(unix)]
        let link = {
            let link = root.join(format!("{PREFIX}7295-{}", random_hex()));
            std::os::unix::fs::symlink(root.join(&kept[0]), &link).unwrap();
            link
        };

        assert_eq!(sweep(root, Duration::from_secs(3600)), 0);
        assert!(left.exists());
        assert_eq!(sweep_port(root, 7296), 0);
        assert!(left.exists(), "another endpoint may be using it");
        assert_eq!(sweep_port(root, 7295), 1);
        fs::create_dir(&left).unwrap();
        assert_eq!(sweep(root, Duration::ZERO), 1);
        assert!(!left.exists() && file.exists());
        #[cfg(unix)]
        assert!(fs::symlink_metadata(&link).is_ok());
        for name in &kept {
            assert!(root.join(name).exists(), "{name}");
        }
        assert_eq!(sweep(&root.join("missing"), Duration::ZERO), 0);
    }
}
