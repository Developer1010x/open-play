//! Where OpenPlay keeps its files: the config and data directories, the folder
//! for received files, and the user's own launcher icon.
use directories::{BaseDirs, ProjectDirs, UserDirs};
use std::path::PathBuf;

const QUALIFIER: &str = "org";
const ORG: &str = "openplay";
const APP: &str = "OpenPlay";

fn project_dirs() -> ProjectDirs {
    ProjectDirs::from(QUALIFIER, ORG, APP).expect("Failed to determine XDG directories")
}

/// Returns `$XDG_CONFIG_HOME/openplay/` (e.g. `~/.config/openplay/`).
pub fn config_dir() -> PathBuf {
    project_dirs().config_dir().to_path_buf()
}

/// Returns `$XDG_DATA_HOME/openplay/` (e.g. `~/.local/share/openplay/`).
pub fn data_dir() -> PathBuf {
    project_dirs().data_dir().to_path_buf()
}

/// The folder received files are saved in: the user's Downloads folder
/// (`$XDG_DOWNLOAD_DIR`, usually `~/Downloads`). If the system names none,
/// `Downloads` in the home folder; with no home folder either, a `received`
/// folder beside OpenPlay's own data. The folder may not exist yet.
pub fn downloads_dir() -> PathBuf {
    match UserDirs::new() {
        Some(dirs) => dirs
            .download_dir()
            .map(|dir| dir.to_path_buf())
            .unwrap_or_else(|| dirs.home_dir().join("Downloads")),
        None => data_dir().join("received"),
    }
}

/// Where a user's own copy of the launcher icon goes, which the desktop prefers
/// to the installed one. `None` where there is no such place: not on Linux, or
/// inside Flatpak, whose data folder the desktop does not look in.
pub fn launcher_icon_path() -> Option<PathBuf> {
    if !cfg!(target_os = "linux") || std::path::Path::new("/.flatpak-info").exists() {
        return None;
    }
    let data = BaseDirs::new()?.data_dir().to_path_buf();
    Some(data.join("icons/hicolor/scalable/apps/org.openplay.OpenPlay.svg"))
}

/// Creates config and data directories if they don't exist.
pub fn ensure_dirs() -> std::io::Result<()> {
    std::fs::create_dir_all(config_dir())?;
    std::fs::create_dir_all(data_dir())?;
    Ok(())
}
