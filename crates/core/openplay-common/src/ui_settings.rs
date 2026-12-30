//! Saving the settings that are changed inside the app.
//!
//! Only their own keys are written. The rest of `config.toml`, comments too,
//! stays as the user wrote it, and a value from the command line (`--name`)
//! never ends up in the file.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use toml_edit::{DocumentMut, Item, Table, TableLike, Value};

use crate::error::OpenPlayError;

/// What the settings page of the apps can change.
#[derive(Default)]
pub struct UiSettings<'a> {
    /// `None`: not changed in this session, so the file keeps its value.
    pub reduce_motion: Option<bool>,
    pub icon_colour: Option<&'a str>,
    pub local_send_enabled: Option<bool>,
    /// Only the actions changed in this session: their name, and their keys,
    /// or `None` to go back to the default. Every other entry stays as it is,
    /// so two programs running at once do not undo each other.
    pub shortcuts: Vec<(&'static str, Option<String>)>,
}

/// Writes `settings` into the config file at `path`, creating it if needed. A
/// file that cannot be read, or that is read only, is an error and is not
/// touched.
///
/// The file is replaced in one step: written beside it under another name with
/// its permissions (it may hold the room PIN; a new file is owner only), then
/// renamed over it, so a crash leaves the old file or the new one, never half
/// of one. A config that is a link (to a dotfiles folder, say) stays a link;
/// its target is written. Saves of several OpenPlay programs take turns through
/// a lock file beside it, so none loses another's change.
pub fn save_ui_settings(path: &Path, settings: &UiSettings) -> Result<(), OpenPlayError> {
    let bad = |e: &dyn std::fmt::Display| OpenPlayError::Config(format!("{}: {e}", path.display()));
    let path = resolve(path).map_err(|e| bad(&e))?;
    let folder = match path.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder.to_path_buf(),
        _ => PathBuf::from("."),
    };
    std::fs::create_dir_all(&folder).map_err(|e| bad(&e))?;
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let _lock = Lock::take(&folder.join(format!(".{name}.openplay-lock"))).map_err(|e| bad(&e))?;
    remove_stale_temps(&folder, &name);

    // Read under the lock, so that a save that came first is in it.
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        Err(e) => return Err(bad(&e)),
    };
    if !text.is_empty() || path.exists() {
        // Opening to write changes nothing, but tells whether we may.
        if let Err(e) = std::fs::OpenOptions::new().write(true).open(&path) {
            return Err(if e.kind() == ErrorKind::PermissionDenied {
                bad(&"the file is read only, so it is left as it is")
            } else {
                bad(&e)
            });
        }
    }
    let mut doc: DocumentMut = text.parse().map_err(|e| bad(&e))?;
    if let Some(reduce) = settings.reduce_motion {
        set(doc.as_table_mut(), "reduce_motion", reduce);
    }
    if let Some(colour) = settings.icon_colour {
        set(doc.as_table_mut(), "icon_colour", colour);
    }
    if let Some(on) = settings.local_send_enabled {
        set(doc.as_table_mut(), "local_send_enabled", on);
    }

    if !settings.shortcuts.is_empty() {
        let shortcuts = doc.entry("shortcuts").or_insert(Item::Table(Table::new()));
        if shortcuts.as_table_like().is_none() {
            // It was no table, so it held no shortcut.
            *shortcuts = Item::Table(Table::new());
        }
        if let Some(table) = shortcuts.as_table_like_mut() {
            for (name, keys) in &settings.shortcuts {
                match keys {
                    Some(keys) => set(table, name, keys.as_str()),
                    None => {
                        table.remove(name);
                    }
                }
            }
        }
    }
    replace(&path, &folder, &name, doc.to_string().as_bytes()).map_err(|e| bad(&e))
}

/// The file `path` stands for: itself, or where its links lead, also when
/// that file does not exist yet.
fn resolve(path: &Path) -> std::io::Result<PathBuf> {
    let mut path = path.to_path_buf();
    for _ in 0..8 {
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                let target = std::fs::read_link(&path)?;
                path = match path.parent() {
                    Some(parent) => parent.join(target),
                    None => target,
                };
            }
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(path),
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("too many links"))
}

/// How long a save waits for another, and when a lock is taken as left behind
/// by a program that ended without removing it.
const LOCK_WAIT: Duration = Duration::from_secs(5);
const LOCK_STALE: Duration = Duration::from_secs(30);

/// A lock file made with `create_new`, which only one can do; removed on drop.
struct Lock(PathBuf);

impl Lock {
    fn take(path: &Path) -> std::io::Result<Lock> {
        let start = Instant::now();
        loop {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
            {
                Ok(_) => return Ok(Lock(path.to_path_buf())),
                // On Windows a lock file that the last save just removed can
                // still be "delete pending", and making it again then fails
                // with PermissionDenied, not AlreadyExists: it is still taken.
                Err(e) if e.kind() == ErrorKind::AlreadyExists || still_held_on_windows(&e) => {
                    let stale = std::fs::metadata(path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age > LOCK_STALE);
                    if stale {
                        let _ = std::fs::remove_file(path);
                    } else if start.elapsed() > LOCK_WAIT {
                        return Err(std::io::Error::other(
                            "another OpenPlay is saving its settings",
                        ));
                    } else {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn temp_prefix(name: &str) -> String {
    format!(".{name}.openplay-save-")
}

/// Removes copies a save left behind when it crashed. Called with the lock
/// held, so no save is writing one now.
fn remove_stale_temps(folder: &Path, name: &str) {
    let prefix = temp_prefix(name);
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let file = entry.file_name();
        let file = file.to_string_lossy();
        if file.starts_with(&prefix) && file.ends_with(".tmp") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Writes `contents` to a new file in `folder` and renames it over `path`.
fn replace(path: &Path, folder: &Path, name: &str, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let temp = folder.join(format!("{}{}.tmp", temp_prefix(name), std::process::id()));
    let old = std::fs::metadata(path).ok();
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        // Never readable by others, not even for a moment.
        let mode = old
            .as_ref()
            .map_or(0o600, |m| m.permissions().mode() & 0o777);
        options.mode(mode);
    }
    let mut file = options.open(&temp)?;
    let result = (|| {
        #[cfg(not(unix))]
        if let Some(old) = &old {
            file.set_permissions(old.permissions())?;
        }
        file.write_all(contents)?;
        file.sync_all()
    })()
    .and_then(|()| {
        drop(file);
        rename_retrying(&temp, path)
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// Whether `e` is Windows saying a file is briefly held by someone else: a file
/// still being deleted, or one a virus scanner or indexer has open. Never true
/// elsewhere, where PermissionDenied means what it says.
fn still_held_on_windows(e: &std::io::Error) -> bool {
    cfg!(windows) && e.kind() == ErrorKind::PermissionDenied
}

/// `rename`, tried again for up to [`LOCK_WAIT`] while Windows says the target
/// is briefly held (see [`still_held_on_windows`]).
fn rename_retrying(from: &Path, to: &Path) -> std::io::Result<()> {
    let start = Instant::now();
    loop {
        match std::fs::rename(from, to) {
            Err(e) if still_held_on_windows(&e) && start.elapsed() < LOCK_WAIT => {
                std::thread::sleep(Duration::from_millis(10));
            }
            result => return result,
        }
    }
}

/// Sets one key. In place where it exists, so that comments around it stay.
fn set(table: &mut dyn TableLike, key: &str, new: impl Into<Value>) {
    let mut new = new.into();
    match table.get_mut(key) {
        Some(item) => {
            if let Some(old) = item.as_value() {
                *new.decor_mut() = old.decor().clone();
            }
            *item = Item::Value(new);
        }
        None => {
            table.insert(key, Item::Value(new));
        }
    }
}
