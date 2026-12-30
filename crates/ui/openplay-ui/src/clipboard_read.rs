//! Reading the clipboard's text for a "Send clipboard" button, at the moment
//! the button is pressed.
//!
//! egui hands over a paste two frames after it is asked for. macOS draws a
//! hidden window only every few seconds, so there the text came after the
//! window had given up waiting (#240), and it was whatever was copied by then.
//! macOS and Windows let a program read at once, so they do. On Linux egui's
//! own way stays: Wayland gives the clipboard only through the window.

/// What came of asking for the clipboard's text.
#[derive(Clone, PartialEq, Eq)]
pub enum CopiedText {
    /// The text that was copied at this moment.
    Text(String),
    /// There is no text, or the system did not give it.
    Nothing,
    /// The text comes as an `egui::Event::Paste` in a later frame.
    Later,
}

/// Reads the system clipboard: the text, or nothing.
type Reader = fn() -> Option<String>;

fn reader_id() -> egui::Id {
    egui::Id::new("openplay-ui-clipboard-reader")
}

/// Lets [`request_copied_text`] read the system clipboard at once where the
/// system can. Call once when the app's window is made. A context without it,
/// as in tests, never touches the real clipboard.
pub fn use_system_clipboard(ctx: &egui::Context) {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    set_clipboard_reader(ctx, || {
        match arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get_text()) {
            Ok(text) => Some(text),
            Err(e) => {
                // The error names the reason only, never the text.
                tracing::warn!("The clipboard could not be read: {e}");
                None
            }
        }
    });
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = ctx;
}

/// Uses `reader` in place of the system clipboard, for tests.
pub fn set_clipboard_reader(ctx: &egui::Context, reader: Reader) {
    ctx.data_mut(|d| d.insert_temp(reader_id(), reader));
}

/// Asks for the clipboard's text. Call only when a person pressed a button
/// that says it sends the clipboard.
pub fn request_copied_text(ctx: &egui::Context) -> CopiedText {
    let Some(read) = ctx.data(|d| d.get_temp::<Reader>(reader_id())) else {
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        return CopiedText::Later;
    };
    match read() {
        // Line ends as egui's own paste gives them.
        Some(text) if !text.is_empty() => CopiedText::Text(text.replace("\r\n", "\n")),
        _ => CopiedText::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reader_answers_at_once_and_without_one_egui_is_asked() {
        let ctx = egui::Context::default();
        assert!(request_copied_text(&ctx) == CopiedText::Later);
        set_clipboard_reader(&ctx, || Some("one\r\ntwo".into()));
        assert!(request_copied_text(&ctx) == CopiedText::Text("one\ntwo".into()));
        for nothing in [(|| None) as Reader, || Some(String::new())] {
            set_clipboard_reader(&ctx, nothing);
            assert!(request_copied_text(&ctx) == CopiedText::Nothing);
        }
    }
}
