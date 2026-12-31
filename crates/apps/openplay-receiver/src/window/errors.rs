//! What the window says when something went wrong: what happened, and what to do
//! next. One table, so that no page shows an error as the program words it; that
//! text goes under "Details" and is in the log.

use crate::net::{no_way_found, BIND_FAILED, NOT_LISTED, NO_DIRECT, SERVER_STOPPED};

/// The reason when the window cannot read the state of the network side.
pub(super) const STATUS_UNAVAILABLE: &str = "Status unavailable";

/// A fault as a person meets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Problem {
    /// Other devices do not find this one by name. It still receives.
    NotListed,
    /// The place on the network where OpenPlay listens could not be had.
    PlaceTaken,
    /// The network side did not start, for any other reason.
    DidNotStart,
    /// It started, and stopped later.
    Stopped,
    /// A Reach cast found no direct way between the two computers.
    NoWay,
    /// A cast's connection went away.
    ConnectionLost,
    /// Any other fault of one cast. This screen goes on receiving.
    CastFailed,
    /// The state of the network side cannot be read.
    Unknown,
    /// Receiving from Apple devices did not start, or stopped.
    AppleOff,
}

impl Problem {
    /// The problem behind the network side's `reason`. `running`: it started.
    pub(super) fn of(reason: &str, running: bool) -> Self {
        if !running {
            return if reason.starts_with(BIND_FAILED) {
                Self::PlaceTaken
            } else {
                Self::DidNotStart
            };
        }
        match reason {
            NOT_LISTED => Self::NotListed,
            NO_DIRECT => Self::NoWay,
            STATUS_UNAVAILABLE | "" => Self::Unknown,
            r if r.starts_with(SERVER_STOPPED) => Self::Stopped,
            r if no_way_found(r) => Self::ConnectionLost,
            _ => Self::CastFailed,
        }
    }

    /// Whether other devices can still reach this one.
    pub(super) fn still_receiving(self) -> bool {
        !matches!(
            self,
            Self::PlaceTaken | Self::DidNotStart | Self::Stopped | Self::Unknown
        )
    }

    pub(super) fn what(self) -> &'static str {
        match self {
            Self::NotListed => "Other devices cannot find this screen by its name.",
            Self::PlaceTaken => "OpenPlay could not start receiving on this computer.",
            Self::DidNotStart => "OpenPlay could not start receiving.",
            Self::Stopped => "OpenPlay stopped receiving.",
            Self::NoWay => "The two devices could not reach each other over the internet.",
            Self::ConnectionLost => "The connection to the other device was lost.",
            Self::CastFailed => "The connection to the other device did not work.",
            Self::Unknown => "Something went wrong, and OpenPlay does not know if it can receive.",
            Self::AppleOff => {
                "Receiving from iPhone, iPad and Mac is off, because something went wrong."
            }
        }
    }

    pub(super) fn next(self) -> &'static str {
        match self {
            Self::NotListed => {
                "It can still receive. Open \"Not listed there?\" below, and type what it \
                 shows on the other device."
            }
            Self::PlaceTaken => {
                "OpenPlay may already be open on this computer. Close the other one, then \
                 open this one again."
            }
            Self::DidNotStart | Self::Stopped | Self::Unknown => {
                "Close OpenPlay and open it again. If that does not help, restart this computer."
            }
            Self::NoWay => {
                "Put both on the same VPN, such as Tailscale. Then share again, and use what \
                 \"Not listed there?\" shows here."
            }
            Self::ConnectionLost => {
                "Check that both devices are on the same Wi-Fi, then share again from the \
                 other device. This screen is ready."
            }
            Self::CastFailed => {
                "Share again from the other device. This screen is ready. If it happens \
                 again, close OpenPlay on both devices and open it again."
            }
            Self::AppleOff => {
                "Open \"More\" below to see what happened, and turn it on again there."
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    const ALL: [Problem; 9] = [
        Problem::NotListed,
        Problem::PlaceTaken,
        Problem::DidNotStart,
        Problem::Stopped,
        Problem::NoWay,
        Problem::ConnectionLost,
        Problem::CastFailed,
        Problem::Unknown,
        Problem::AppleOff,
    ];

    /// Words a beginner does not know. They stay under "Not listed there?",
    /// "More" and "Details".
    const TECHNICAL: &[&str] = &[
        "airplay",
        "miracast",
        "webrtc",
        "raop",
        "uxplay",
        "vnc",
        "mdns",
        "mbps",
        "kbps",
        "fps",
        "frames per second",
        "port",
        "address",
        "ip",
        "relay",
        "stun",
        "fingerprint",
        "pixel",
        "pixels",
        "receiver",
        "sender",
        "signaling",
    ];

    /// The technical words in `text`, as whole words.
    pub(in crate::window) fn technical_words(text: &str) -> Vec<&'static str> {
        let words: String = text
            .to_lowercase()
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { ' ' })
            .collect();
        let words = format!(
            " {} ",
            words.split_whitespace().collect::<Vec<_>>().join(" ")
        );
        TECHNICAL
            .iter()
            .copied()
            .filter(|t| words.contains(&format!(" {t} ")))
            .collect()
    }

    #[test]
    fn every_problem_says_what_happened_and_what_to_do() {
        for p in ALL {
            for text in [p.what(), p.next()] {
                assert!(text.len() > 20 && text.ends_with('.'), "{p:?}: {text:?}");
                assert_eq!(technical_words(text), [""; 0], "{p:?}: {text:?}");
                // Marks of an error as a program writes it.
                assert!(!text.contains([':', '{', '_', '\n']), "{p:?}: {text:?}");
            }
            assert_ne!(p.what(), p.next());
        }
        // The word test itself finds one.
        assert_eq!(technical_words("Add 1.2.3.4, port 7290"), ["port"]);
    }

    /// "This screen is ready" is said only where the network side goes on.
    #[test]
    fn readiness_is_claimed_only_where_it_is_true() {
        for p in ALL {
            let claims = format!("{} {}", p.what(), p.next()).contains("is ready");
            assert!(!claims || p.still_receiving(), "{p:?}");
        }
        assert!(!Problem::Unknown.still_receiving());
    }

    #[test]
    fn each_reason_of_the_network_side_has_its_text() {
        let stopped = format!("{SERVER_STOPPED}: broken pipe");
        let bind = format!("{BIND_FAILED}: address in use");
        for (reason, running, wanted) in [
            (NOT_LISTED, true, Problem::NotListed),
            (NO_DIRECT, true, Problem::NoWay),
            (stopped.as_str(), true, Problem::Stopped),
            ("Peer connection failed", true, Problem::ConnectionLost),
            ("Peer connection closed", true, Problem::ConnectionLost),
            (
                "Media pipeline error: no decoder",
                true,
                Problem::CastFailed,
            ),
            (
                "Could not start video: no element",
                true,
                Problem::CastFailed,
            ),
            // Nothing is known then, so nothing is promised.
            (STATUS_UNAVAILABLE, true, Problem::Unknown),
            ("", true, Problem::Unknown),
            (bind.as_str(), false, Problem::PlaceTaken),
            ("Failed to build the runtime", false, Problem::DidNotStart),
        ] {
            assert_eq!(Problem::of(reason, running), wanted, "{reason:?}");
        }
    }
}
