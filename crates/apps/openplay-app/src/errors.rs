//! What the PC app says when receiving does not start or a remote screen cannot be
//! seen: what happened, and what to do next. The raw error is in the log and under
//! "Details". The sharing page has a table of its own (`openplay-sender`,
//! `app/errors.rs`).

use openplay_ui::Problem;

/// `raw` is a piece of the technical text; the two others are shown in its place.
type Row = (&'static str, &'static str, &'static str);

const RECEIVING: &[Row] = &[
    (
        "Failed to bind the signaling port",
        "Another program on this computer is in the way.",
        "Close any other OpenPlay window, then press Start receiving again.",
    ),
    (
        "TLS",
        "OpenPlay could not read or make its own key on this computer.",
        "Check that the disk is not full, then press Start receiving again.",
    ),
];
const RECEIVING_ELSE: Row = (
    "",
    "Receiving could not be started.",
    "Close OpenPlay, open it again and press Start receiving once more.",
);

const VIEWING: &[Row] = &[
    (
        "asks for a VNC password",
        "That computer asks for a VNC password.",
        "Tick \"Use a VNC password\" if you accept that this login is weak and not encrypted, \
         type it, and connect again.",
    ),
    (
        "The password was not accepted",
        "The password was not accepted.",
        "Type it again and connect once more.",
    ),
    (
        "needs no password",
        "That computer needs no password, so anyone on the network could use it.",
        "Tick \"Allow a computer with no password\" to view it anyway.",
    ),
    (
        "did not answer",
        "That computer did not answer.",
        "Check the address, and that screen sharing (VNC) is switched on there.",
    ),
    (
        "no connection",
        "That computer could not be reached.",
        "Check the address, and that screen sharing (VNC) is switched on there.",
    ),
];
const VIEWING_ELSE: Row = (
    "",
    "The screen of that computer cannot be shown.",
    "Connect again. If it does not help, try another VNC program on that computer.",
);

fn words(table: &[Row], otherwise: Row, raw: &str) -> Problem {
    let (_, what, next) = table
        .iter()
        .find(|(piece, ..)| raw.contains(piece))
        .copied()
        .unwrap_or(otherwise);
    Problem::new(what, next).with_details(raw)
}

/// Why receiving did not start.
pub fn receiving(raw: &str) -> Problem {
    words(RECEIVING, RECEIVING_ELSE, raw)
}

/// Why a remote screen cannot be seen.
pub fn viewing(raw: &str) -> Problem {
    words(VIEWING, VIEWING_ELSE, raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote_view_model::AuthError;

    #[test]
    fn every_problem_has_two_plain_sentences_and_keeps_the_raw_text_apart() {
        let rows = [RECEIVING, VIEWING].concat();
        for (_, what, next) in rows.into_iter().chain([RECEIVING_ELSE, VIEWING_ELSE]) {
            for text in [what, next] {
                assert!(text.len() > 8 && text.ends_with('.'), "{text:?}");
                assert!(!text.contains("  "), "{text:?}");
            }
            for technical in ["TLS", "port", "signaling", "receiver", "certificate"] {
                assert!(!what.contains(technical), "{technical} in {what:?}");
            }
        }
        let raw = "Failed to bind the signaling port: Address already in use (os error 48)";
        let problem = receiving(raw);
        assert!(problem.next.contains("other OpenPlay window"));
        assert!(!problem.what.contains("os error"));
        assert_eq!(problem.details.as_deref(), Some(raw));
        assert_eq!(receiving("0x5").what, RECEIVING_ELSE.1);
    }

    /// Each row is found by the text it was written for.
    #[test]
    fn the_reasons_for_no_remote_screen_are_known() {
        for (raw, told) in [
            ("the computer did not answer", "did not answer"),
            ("no connection (connection refused)", "could not be reached"),
            ("The password was not accepted", "not accepted"),
            (AuthError::NoPasswordNotAllowed.text(), "needs no password"),
            ("the server sent too many rectangles", "cannot be shown"),
        ] {
            assert!(viewing(raw).what.contains(told), "{raw}");
        }
    }
}
