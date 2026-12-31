//! The spool: a private folder where a job lies while it waits for its
//! answer. The folder is owner-only (0700) and each file is made new and
//! owner-only (0600); on Windows the folder has the permissions of the place
//! the caller chose. What a run that was killed left behind is deleted at the
//! next start.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Most folder entries a sweep looks at. It only reads names.
const MAX_SWEEP_ENTRIES: usize = 10_000;

/// The spool folder.
#[derive(Debug)]
pub struct Spool {
    dir: PathBuf,
}

impl Spool {
    /// Makes the folder if it is missing, makes it owner-only, and deletes
    /// every spool file in it. One spool folder is for one running Print
    /// Inbox: a second one that opens it deletes the first one's waiting job.
    pub fn open(dir: &Path) -> io::Result<Self> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(dir)?;
        // The entry itself: a link to a folder is not taken.
        if !fs::symlink_metadata(dir)?.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the spool folder is not a plain folder",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
        let spool = Self {
            dir: dir.to_path_buf(),
        };
        spool.sweep();
        Ok(spool)
    }

    fn sweep(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten().take(MAX_SWEEP_ENTRIES) {
            let ours = entry
                .file_name()
                .to_str()
                .and_then(|n| n.strip_prefix("job-"))
                .and_then(|n| n.strip_suffix(".spool"))
                .is_some_and(digits);
            // A plain file with our name; never a link, never a folder.
            if ours && fs::symlink_metadata(entry.path()).is_ok_and(|m| m.is_file()) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    /// Where the file of job `id` is, or would be.
    pub fn path(&self, id: i32) -> PathBuf {
        self.dir.join(format!("job-{id}.spool"))
    }

    /// Makes the file for job `id`. Fails if anything has that name, a link
    /// included: `create_new` never follows one.
    pub fn create(&self, id: i32) -> io::Result<(PathBuf, File)> {
        let path = self.path(id);
        let file = new_private_file(&path)?;
        Ok((path, file))
    }

    /// Deletes a spooled file. A file that is already gone is not an error.
    pub fn remove(&self, path: &Path) {
        if path.parent() == Some(self.dir.as_path()) {
            let _ = fs::remove_file(path);
        }
    }
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// A new file, owner-only on Unix. Fails if the name is taken.
pub(crate) fn new_private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// A value chosen once per run of the program. It only has to differ between
/// runs; it protects nothing.
fn run_mark() -> u32 {
    static MARK: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MARK.get_or_init(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        nanos ^ std::process::id().rotate_left(16)
    })
}

/// The name of the half-written copy of job `id` in the folder where files
/// are saved: hidden, ending in `.part`, and a name `sanitize_file_name`
/// lets no sender choose (it starts with `.openplay-`).
pub(crate) fn half_file_name(id: i32) -> String {
    format!(".openplay-print-{:08x}-{id}.part", run_mark())
}

/// Deletes the half-written copies that runs killed in the middle of a save
/// left in `save_dir`: plain files with the name of [`half_file_name`] and a
/// mark from another run, owner-only on Unix, untouched for `older_than`.
/// Returns how many went.
pub(crate) fn remove_stale_half_files(save_dir: &Path, older_than: Duration) -> usize {
    let Ok(entries) = fs::read_dir(save_dir) else {
        return 0;
    };
    let this_run = format!("{:08x}", run_mark());
    let mut removed = 0;
    for entry in entries.flatten().take(MAX_SWEEP_ENTRIES) {
        let name = entry.file_name();
        let Some((mark, id)) = name
            .to_str()
            .and_then(|n| n.strip_prefix(".openplay-print-"))
            .and_then(|n| n.strip_suffix(".part"))
            .and_then(|n| n.split_once('-'))
        else {
            continue;
        };
        let hex = mark.len() == 8 && mark.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if !hex || !digits(id) || mark == this_run {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        #[cfg(unix)]
        let private = {
            use std::os::unix::fs::PermissionsExt;
            meta.permissions().mode() & 0o777 == 0o600
        };
        #[cfg(not(unix))]
        let private = true;
        let old = meta
            .modified()
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age >= older_than);
        if meta.is_file() && private && old && fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn the_folder_and_its_files_are_owner_only() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("a").join("spool");
        let spool = Spool::open(&dir).unwrap();
        let (path, mut file) = spool.create(7).unwrap();
        file.write_all(b"x").unwrap();
        assert_eq!(path, dir.join("job-7.spool"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_was_open_to_others_is_closed() {
        use std::os::unix::fs::PermissionsExt;
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("spool");
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        Spool::open(&dir).unwrap();
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    #[test]
    fn a_taken_name_is_never_written_over() {
        let base = tempfile::tempdir().unwrap();
        let spool = Spool::open(base.path()).unwrap();
        let (path, _file) = spool.create(1).unwrap();
        fs::write(&path, b"first").unwrap();
        assert_eq!(
            spool.create(1).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&path).unwrap(), b"first");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_neither_followed_nor_taken_as_the_folder() {
        let base = tempfile::tempdir().unwrap();
        let real = base.path().join("real");
        fs::create_dir(&real).unwrap();
        let link = base.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(Spool::open(&link).is_err());

        let spool = Spool::open(&real).unwrap();
        let outside = base.path().join("outside.txt");
        fs::write(&outside, b"keep").unwrap();
        std::os::unix::fs::symlink(&outside, real.join("job-1.spool")).unwrap();
        assert!(spool.create(1).is_err());
        assert_eq!(fs::read(&outside).unwrap(), b"keep");
        // The sweep deletes no link and nothing a link points to.
        drop(spool);
        Spool::open(&real).unwrap();
        assert_eq!(fs::read(&outside).unwrap(), b"keep");
        assert!(fs::symlink_metadata(real.join("job-1.spool")).is_ok());
    }

    #[test]
    fn the_start_sweeps_spool_files_and_nothing_else() {
        let base = tempfile::tempdir().unwrap();
        let spool = Spool::open(base.path()).unwrap();
        drop(spool.create(1).unwrap());
        drop(spool.create(22).unwrap());
        for other in [
            "notes.txt",
            "job-.spool",
            "job-1.spool.bak",
            "job-x.spool",
            "ajob-1.spool",
        ] {
            fs::write(base.path().join(other), b"keep").unwrap();
        }
        fs::create_dir(base.path().join("job-3.spool")).unwrap();
        Spool::open(base.path()).unwrap();
        let mut left: Vec<_> = fs::read_dir(base.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "ajob-1.spool",
                "job-.spool",
                "job-1.spool.bak",
                "job-3.spool",
                "job-x.spool",
                "notes.txt"
            ]
        );
    }

    #[test]
    fn remove_deletes_only_inside_the_spool() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("spool");
        let spool = Spool::open(&dir).unwrap();
        let (path, file) = spool.create(1).unwrap();
        drop(file);
        let outside = base.path().join("outside.txt");
        fs::write(&outside, b"keep").unwrap();
        spool.remove(&outside);
        assert!(outside.exists());
        spool.remove(&path);
        assert!(!path.exists());
        spool.remove(&path);
    }

    #[test]
    fn only_old_half_files_of_another_run_are_removed() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path();
        let mark = format!("{:08x}", run_mark());
        let other = if mark == "0000abcd" {
            "0000abce"
        } else {
            "0000abcd"
        };
        let stale = dir.join(format!(".openplay-print-{other}-3.part"));
        drop(new_private_file(&stale).unwrap());
        let own = dir.join(half_file_name(3));
        drop(new_private_file(&own).unwrap());
        for keep in [
            "holiday.pdf",
            ".openplay-print-0000abcd-3.part.pdf",
            ".openplay-print-0000ABCD-5.part",
            ".openplay-print-0000abcd-x.part",
            ".openplay-print-abcd-3.part",
            ".openplay-0000abcd-1-0.part",
        ] {
            drop(new_private_file(&dir.join(keep)).unwrap());
        }
        fs::create_dir(dir.join(format!(".openplay-print-{other}-4.part"))).unwrap();
        // Too young: nothing goes.
        assert_eq!(remove_stale_half_files(dir, Duration::from_secs(600)), 0);
        assert!(stale.exists());
        assert_eq!(remove_stale_half_files(dir, Duration::ZERO), 1);
        assert!(!stale.exists());
        assert!(own.exists());
        assert_eq!(fs::read_dir(dir).unwrap().count(), 8);
    }
}
