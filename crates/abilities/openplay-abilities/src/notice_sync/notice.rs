//! A notice from the phone: untrusted in, checked out.

use std::fmt;

use openplay_protocol::is_hidden_or_misleading;
use thiserror::Error;

/// Longest id, in characters.
pub const MAX_ID_CHARS: usize = 64;
/// Longest app id (an Android package name is far shorter), in characters.
pub const MAX_APP_ID_CHARS: usize = 128;
/// Longest app label, in characters.
pub const MAX_APP_LABEL_CHARS: usize = 64;
/// Longest title shown; longer text is cut and ends with "…".
pub const MAX_TITLE_CHARS: usize = 100;
/// Longest body shown; longer text is cut and ends with "…".
pub const MAX_BODY_CHARS: usize = 500;
/// A text field longer than this many bytes is refused before it is looked at.
pub const MAX_RAW_FIELD_BYTES: usize = 16 * 1024;

/// Why a notice was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NoticeError {
    #[error("{0} is empty")]
    Empty(&'static str),
    #[error("{0} is too long")]
    TooLong(&'static str),
    #[error("{0} has a character that is not allowed")]
    BadChar(&'static str),
    #[error("the notice has no title and no body")]
    NoText,
}

/// A notice as it arrived. Nothing about it is trusted.
#[derive(Clone, PartialEq, Eq)]
pub struct RawNotice {
    pub id: String,
    pub app_id: String,
    pub app_label: String,
    pub title: String,
    pub body: String,
    /// When the phone says it was posted, milliseconds since the Unix epoch.
    /// Shown, never used for any decision.
    pub posted_at_ms: u64,
}

impl fmt::Debug for RawNotice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawNotice")
            .field("title_len", &self.title.len())
            .field("body_len", &self.body.len())
            .finish_non_exhaustive()
    }
}

/// A notice that passed [`sanitize`]. Its text has no control, bidi or hidden
/// characters and is within the limits.
#[derive(Clone, PartialEq, Eq)]
pub struct Notice {
    id: String,
    app_id: String,
    app_label: String,
    title: String,
    body: String,
    posted_at_ms: u64,
}

impl Notice {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn app_id(&self) -> &str {
        &self.app_id
    }
    pub fn app_label(&self) -> &str {
        &self.app_label
    }
    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn body(&self) -> &str {
        &self.body
    }
    pub fn posted_at_ms(&self) -> u64 {
        self.posted_at_ms
    }
}

impl fmt::Debug for Notice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Notice")
            .field("title_len", &self.title.len())
            .field("body_len", &self.body.len())
            .finish_non_exhaustive()
    }
}

fn check_plain(field: &'static str, v: &str, max: usize) -> Result<(), NoticeError> {
    if v.trim().is_empty() {
        return Err(NoticeError::Empty(field));
    }
    if v.len() > MAX_RAW_FIELD_BYTES || v.chars().count() > max {
        return Err(NoticeError::TooLong(field));
    }
    if v.chars()
        .any(|c| is_hidden_or_misleading(c) || c.is_whitespace())
    {
        return Err(NoticeError::BadChar(field));
    }
    Ok(())
}

/// An id or app id: no whitespace, no hidden character, within the limit.
pub(crate) fn check_app_id(v: &str) -> Result<(), NoticeError> {
    check_plain("app id", v, MAX_APP_ID_CHARS)
}

fn check_id(v: &str) -> Result<(), NoticeError> {
    check_plain("id", v, MAX_ID_CHARS)
}

/// Remove every hidden or misleading character. Whitespace other than the
/// newline becomes a space; a newline is kept only if `keep_newlines`, and
/// runs of blank lines collapse to one. Then trim and cut to `max` chars.
fn clean(v: &str, keep_newlines: bool, max: usize) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    let mut newlines = 0usize;
    for c in v.chars() {
        if c == '\n' && keep_newlines {
            newlines += 1;
            continue;
        }
        if c == '\r' || (c.is_whitespace() && !is_hidden_or_misleading(c)) || c == '\t' || c == '\n'
        {
            pending_space = true;
            continue;
        }
        if is_hidden_or_misleading(c) {
            continue;
        }
        if !out.is_empty() {
            if newlines > 0 {
                out.push('\n');
            } else if pending_space {
                out.push(' ');
            }
        }
        newlines = 0;
        pending_space = false;
        out.push(c);
    }
    if out.chars().count() > max {
        out = out.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
    }
    out
}

/// Check an untrusted notice. Id, app id and app label that break the rules
/// are refused; title and body are cleaned and cut. At least one of title and
/// body must have visible text left.
pub fn sanitize(raw: &RawNotice) -> Result<Notice, NoticeError> {
    check_id(&raw.id)?;
    check_app_id(&raw.app_id)?;
    if raw.app_label.len() > MAX_RAW_FIELD_BYTES {
        return Err(NoticeError::TooLong("app label"));
    }
    let app_label = clean(&raw.app_label, false, usize::MAX);
    if app_label.is_empty() {
        return Err(NoticeError::Empty("app label"));
    }
    if app_label.chars().count() > MAX_APP_LABEL_CHARS {
        return Err(NoticeError::TooLong("app label"));
    }
    if raw.title.len() > MAX_RAW_FIELD_BYTES {
        return Err(NoticeError::TooLong("title"));
    }
    if raw.body.len() > MAX_RAW_FIELD_BYTES {
        return Err(NoticeError::TooLong("body"));
    }
    let title = clean(&raw.title, false, MAX_TITLE_CHARS);
    let body = clean(&raw.body, true, MAX_BODY_CHARS);
    if title.is_empty() && body.is_empty() {
        return Err(NoticeError::NoText);
    }
    Ok(Notice {
        id: raw.id.clone(),
        app_id: raw.app_id.clone(),
        app_label,
        title,
        body,
        posted_at_ms: raw.posted_at_ms,
    })
}
