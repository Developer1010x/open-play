//! macOS' own "choose files" window, for Quick Send.
//!
//! The window is shown by `/usr/bin/osascript` running a script that never
//! changes: nothing the person or the network typed is put into it.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

/// The whole of the script, around the one line that opens the window.
/// Closing the window (error -128) gives no output. A name with a line break
/// in it is refused, so that one line of the output is always one chosen path.
#[cfg(target_os = "macos")]
macro_rules! script {
    ($choose:literal) => {
        concat!(
            "try\n",
            "set chosen to ",
            $choose,
            " with multiple selections allowed\n",
            "on error number -128\n",
            "return \"\"\n",
            "end try\n",
            "set out to \"\"\n",
            "repeat with one in chosen\n",
            "set p to POSIX path of (contents of one)\n",
            "if p contains linefeed then error \"A name has a line break in it\"\n",
            "set out to out & p & linefeed\n",
            "end repeat\n",
            "return out",
        )
    };
}

#[cfg(target_os = "macos")]
const CHOOSE_FILES: &str = script!("choose file with prompt \"Choose files to send\"");
#[cfg(target_os = "macos")]
const CHOOSE_FOLDERS: &str = script!("choose folder with prompt \"Choose a folder to send\"");

/// What the person chose. Nothing, if they closed the window.
#[cfg(target_os = "macos")]
pub(super) async fn choose(folder: bool) -> anyhow::Result<Vec<PathBuf>> {
    use anyhow::Context;

    // The window blocks `osascript` till it is closed.
    tokio::task::spawn_blocking(move || {
        let script = if folder { CHOOSE_FOLDERS } else { CHOOSE_FILES };
        let output = std::process::Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(script)
            .stdin(std::process::Stdio::null())
            .output()
            .context("osascript could not be started")?;
        if !output.status.success() {
            anyhow::bail!(
                "osascript: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        parse_paths(&output.stdout)
    })
    .await?
}

/// The paths in the script's output: one on each line, each from the root.
/// Read as bytes and split at line ends only, so spaces, commas and any
/// Unicode in a name are kept as they are.
fn parse_paths(output: &[u8]) -> anyhow::Result<Vec<PathBuf>> {
    output
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| {
            anyhow::ensure!(
                line.starts_with(b"/"),
                "the file chooser gave a line that is not a full path"
            );
            Ok(PathBuf::from(OsStr::from_bytes(line)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compiled only, never run: running one opens a window and waits for a
    /// person.
    #[cfg(target_os = "macos")]
    #[test]
    fn both_scripts_are_valid_applescript() {
        for (name, script) in [("files", CHOOSE_FILES), ("folders", CHOOSE_FOLDERS)] {
            let compiled = std::env::temp_dir().join(format!(
                "openplay-choose-{name}-{}.scpt",
                std::process::id()
            ));
            let output = std::process::Command::new("/usr/bin/osacompile")
                .arg("-o")
                .arg(&compiled)
                .arg("-e")
                .arg(script)
                .output()
                .unwrap();
            let _ = std::fs::remove_file(&compiled);
            assert!(
                output.status.success(),
                "{name}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    #[test]
    fn nothing_chosen_is_no_paths() {
        assert!(parse_paths(b"").unwrap().is_empty());
        assert!(parse_paths(b"\n").unwrap().is_empty());
    }

    #[test]
    fn one_path_on_each_line() {
        let paths = parse_paths(b"/Users/a/one.txt\n/Users/a/two.txt\n\n").unwrap();
        assert_eq!(
            paths,
            [
                PathBuf::from("/Users/a/one.txt"),
                PathBuf::from("/Users/a/two.txt")
            ]
        );
    }

    #[test]
    fn spaces_commas_and_unicode_stay_in_the_name() {
        let output = "/Users/a/My Files/a, b.txt\n/Users/a/r\u{e9}sum\u{e9} \u{6587}\u{4ef6}.pdf\n";
        let paths = parse_paths(output.as_bytes()).unwrap();
        assert_eq!(
            paths,
            [
                PathBuf::from("/Users/a/My Files/a, b.txt"),
                PathBuf::from("/Users/a/r\u{e9}sum\u{e9} \u{6587}\u{4ef6}.pdf")
            ]
        );
    }

    #[test]
    fn a_folder_keeps_its_name() {
        let paths = parse_paths(b"/Users/a/Holiday photos/\n").unwrap();
        assert_eq!(paths[0].file_name().unwrap(), "Holiday photos");
    }

    #[test]
    fn no_path_has_a_line_break_in_it() {
        let paths = parse_paths(b"/a/one\r.txt\n/a/two\n").unwrap();
        assert_eq!(paths.len(), 2);
        for path in paths {
            assert!(!path.as_os_str().as_bytes().contains(&b'\n'));
        }
    }

    /// What a name with a line break would look like, had the script let it
    /// through: its second half must not be taken for a file of its own.
    #[test]
    fn a_line_that_is_not_a_full_path_is_refused() {
        assert!(parse_paths(b"/a/one\ntwo.txt\n").is_err());
        assert!(parse_paths(b"relative.txt\n").is_err());
    }

    #[test]
    fn a_name_that_is_not_unicode_is_kept() {
        let paths = parse_paths(b"/a/\xff.bin\n").unwrap();
        assert_eq!(paths[0].as_os_str().as_bytes(), b"/a/\xff.bin");
    }
}
