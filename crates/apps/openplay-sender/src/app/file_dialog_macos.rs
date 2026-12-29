//! macOS' own "choose files" window, for Quick Send.
//!
//! The window is an `NSOpenPanel` shown by OpenPlay's own process, so it is in
//! front when OpenPlay is. It is made on the main thread, which AppKit needs,
//! and does not block it: the window's event loop goes on while it is open.

use std::cell::Cell;
use std::path::PathBuf;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSModalResponse, NSModalResponseCancel, NSModalResponseOK, NSOpenPanel};
use objc2_foundation::{NSArray, NSString, NSURL};
use tokio::sync::oneshot;

/// What the person chose. Nothing, if they closed the window.
pub(super) async fn choose(folder: bool) -> anyhow::Result<Vec<PathBuf>> {
    let (chosen_tx, chosen_rx) = oneshot::channel();
    // The main queue is served by the window's event loop.
    DispatchQueue::main().exec_async(move || show(folder, chosen_tx));
    chosen_rx
        .await
        .map_err(|_| anyhow::anyhow!("the file chooser was not shown"))
}

/// Opens the window and returns at once. `chosen` gets the answer when the
/// person closes it; it is dropped unanswered when the window could not be
/// shown.
fn show(folder: bool, chosen: oneshot::Sender<Vec<PathBuf>>) {
    // Blocks run on the main queue are on the main thread. Should that ever
    // not hold, no AppKit call is made.
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let panel = NSOpenPanel::openPanel(main_thread);
    panel.setCanChooseFiles(!folder);
    panel.setCanChooseDirectories(folder);
    panel.setAllowsMultipleSelection(true);
    panel.setMessage(Some(&NSString::from_str(if folder {
        "Choose a folder to send"
    } else {
        "Choose files to send"
    })));
    panel.setPrompt(Some(&NSString::from_str("Send")));

    // AppKit's block type may be called more than once; this one answers once.
    let chosen = Cell::new(Some(chosen));
    let shown = panel.clone();
    let closed = RcBlock::new(move |response: NSModalResponse| {
        let Some(chosen) = chosen.take() else {
            return;
        };
        let paths = if response == NSModalResponseOK {
            file_paths(&shown.URLs())
        } else if response == NSModalResponseCancel {
            Vec::new()
        } else {
            // The window was not shown: dropping `chosen` reports it.
            return;
        };
        // Nobody is waiting any more when the cast's task has gone.
        let _ = chosen.send(paths);
    });
    panel.beginWithCompletionHandler(&closed);
}

/// The chosen items as paths from the root. One that is not a file on this
/// computer is left out.
fn file_paths(urls: &NSArray<NSURL>) -> Vec<PathBuf> {
    urls.iter()
        // `to_file_path` gives the path part of any address, a web one too.
        .filter(|url| url.isFileURL())
        .filter_map(|url| url.to_file_path())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // No test here opens the window: that needs a person.

    fn urls(paths: &[&str]) -> objc2::rc::Retained<NSArray<NSURL>> {
        let urls: Vec<_> = paths
            .iter()
            .map(|path| NSURL::from_file_path(path).unwrap())
            .collect();
        NSArray::from_retained_slice(&urls)
    }

    #[test]
    fn nothing_chosen_is_no_paths() {
        assert!(file_paths(&urls(&[])).is_empty());
    }

    #[test]
    fn one_path_for_each_item_in_order() {
        assert_eq!(
            file_paths(&urls(&["/Users/a/one.txt", "/Users/a/two.txt"])),
            [
                PathBuf::from("/Users/a/one.txt"),
                PathBuf::from("/Users/a/two.txt")
            ]
        );
    }

    #[test]
    fn spaces_commas_and_unicode_stay_in_the_name() {
        assert_eq!(
            file_paths(&urls(&[
                "/Users/a/My Files/a, b.txt",
                "/Users/a/r\u{e9}sum\u{e9} \u{6587}\u{4ef6}.pdf"
            ])),
            [
                PathBuf::from("/Users/a/My Files/a, b.txt"),
                PathBuf::from("/Users/a/r\u{e9}sum\u{e9} \u{6587}\u{4ef6}.pdf")
            ]
        );
    }

    #[test]
    fn a_folder_keeps_its_name() {
        let paths = file_paths(&urls(&["/Users/a/Holiday photos/"]));
        assert_eq!(paths[0].file_name().unwrap(), "Holiday photos");
    }

    #[test]
    fn a_line_break_in_a_name_does_not_make_two_files() {
        let paths = file_paths(&urls(&["/a/one\ntwo.txt"]));
        assert_eq!(paths, [PathBuf::from("/a/one\ntwo.txt")]);
    }

    #[test]
    fn an_item_that_is_not_a_file_is_left_out() {
        let web = NSURL::URLWithString(&NSString::from_str("https://example.org/a.txt")).unwrap();
        let file = NSURL::from_file_path("/Users/a/one.txt").unwrap();
        let paths = file_paths(&NSArray::from_retained_slice(&[web, file]));
        assert_eq!(paths, [PathBuf::from("/Users/a/one.txt")]);
    }
}
