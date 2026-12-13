//! What a paired device can ask to do.

use serde::{Deserialize, Serialize};

/// One thing a paired device may be allowed to do. Each one is asked for and
/// granted on its own: allowing a cast never turns on typing or the clipboard.
///
/// The serialised names (`"cast"`, `"second_screen"`, `"remote_view"`, ...) are
/// part of the wire format, so a variant is never renamed; a test pins them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ability {
    Cast,
    Audio,
    SecondScreen,
    Input,
    Clipboard,
    Files,
    Link,
    Notices,
    Camera,
    RemoteView,
}

impl Ability {
    /// Every ability, in declaration order.
    pub const ALL: [Ability; 10] = [
        Ability::Cast,
        Ability::Audio,
        Ability::SecondScreen,
        Ability::Input,
        Ability::Clipboard,
        Ability::Files,
        Ability::Link,
        Ability::Notices,
        Ability::Camera,
        Ability::RemoteView,
    ];

    /// Whether a grant may outlive the session. Only the low-risk abilities:
    /// opening a link, and files (each transfer still asks). Never input or
    /// remote view — those let the other device act as the user.
    pub fn allows_always(self) -> bool {
        matches!(self, Ability::Link | Ability::Files)
    }

    /// The end of the prompt sentence: "<device> wants to <this>".
    pub fn prompt_text(self) -> &'static str {
        match self {
            Ability::Cast => "show its screen here",
            Ability::Audio => "play sound here",
            Ability::SecondScreen => "use this screen as a second screen",
            Ability::Input => {
                "use its keyboard and mouse to control this computer. It will be able to do anything you can do here"
            }
            Ability::Clipboard => "share your clipboard",
            Ability::Files => "send you files",
            Ability::Link => "open links here",
            Ability::Notices => "show its notifications here",
            Ability::Camera => "use this device's camera",
            Ability::RemoteView => "see and control this screen",
        }
    }
}
