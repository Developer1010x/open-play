//! What the sharing window says when something does not work: what happened, and
//! what to do next.
//!
//! The casting code gives its reasons in its own, technical words. They stay as
//! they are in the log, for the command line, and under "Details". [`TABLE`] turns
//! each into words for the person at the screen. Nothing is decided by it: whether a
//! cast goes on is never read from these texts.

use openplay_ui::Problem;

use crate::casting::told_wait;
use crate::control::{CastControl, CastStats};

/// `raw` is a piece of the technical text, `what` and `next` are shown in its place.
struct Row {
    raw: &'static str,
    what: &'static str,
    next: &'static str,
}

const fn row(raw: &'static str, what: &'static str, next: &'static str) -> Row {
    Row { raw, what, next }
}

const ANSWERS_NOT: &str = "Check that OpenPlay is open there and Start receiving was pressed, \
                           and that both devices are on the same Wi-Fi. Then share again.";
const NOT_PROVED: &str = "Ask the person at that screen whether they see your request. If they \
                          do not, do not share to it.";
const SCREEN_PERMISSION: &str = if cfg!(target_os = "macos") {
    "Open System Settings, Privacy & Security, Screen Recording, and switch OpenPlay on. Then \
     open OpenPlay again."
} else if cfg!(target_os = "linux") {
    "Share again, and choose a screen in the window that asks what to share."
} else {
    "Share again. If it does not help, restart this computer."
};
const SHARE_AGAIN: &str = "Share again.";
const TRY_AGAIN: &str = "Try again.";
const RESTART: &str = "Share again. If it happens again, close OpenPlay and open it again.";
const FILES_AGAIN: &str = "Send the files again.";
const RENAME: &str = "Rename it, then send the files again.";
const FEWER_FILES: &str = "Send fewer files at a time.";
const INSTALL: &str = "Install OpenPlay again with all its parts. The installing page of its \
                       documentation lists them.";
const TV_DOES_NOT: &str = "Open OpenPlay on that device instead, if it can run it.";

/// Every reason the window can be given. The first row that is found in the text is
/// used, so a row that names one case stands before a row for many cases.
static TABLE: &[Row] = &[
    // Asking the other screen, and the code.
    row(
        "It may be busy with another device",
        "That screen is busy, or it makes you wait after a refused try.",
        "Wait a little, then share again.",
    ),
    row(
        "cannot take files without a cast",
        "That screen cannot take files by themselves.",
        "Share to it first and send the files then, or update OpenPlay there.",
    ),
    row(
        "declined the files",
        "The person at the other screen said no to the files.",
        "Ask them to press Allow, then send the files again.",
    ),
    row(
        "declined the cast",
        "The person at the other screen said no.",
        "Ask them to press Allow, then share again.",
    ),
    row(
        "different OpenPlay version",
        "The two devices have different versions of OpenPlay.",
        "Update OpenPlay on both, then share again.",
    ),
    row(
        "does not support H.264",
        "That screen cannot show the kind of picture this computer sends.",
        TV_DOES_NOT,
    ),
    row(
        "The old pairing did not match",
        "That screen no longer remembers this computer.",
        "Share again and type the new code it shows.",
    ),
    row(
        "Wrong code",
        "That was not the code on the other screen.",
        "Share again and type the new code it shows. Each code works only once.",
    ),
    row(
        "could not prove it knows the code",
        "That screen could not prove that it is the right one, so nothing was shared.",
        NOT_PROVED,
    ),
    row(
        "not the receiver paired with earlier",
        "That is not the screen you shared to before, so nothing was shared.",
        NOT_PROVED,
    ),
    row(
        "accepted without checking the code",
        "That screen did not check the code, so nothing was shared.",
        NOT_PROVED,
    ),
    row(
        "which was never",
        "That screen answered a question nobody asked, so nothing was shared.",
        NOT_PROVED,
    ),
    row(
        "expects a pairing",
        "That screen remembers this computer, but this computer does not remember it.",
        "Press Forget remembered devices on the other screen, then share again.",
    ),
    row(
        "did not publish a certificate fingerprint",
        "That screen did not say how to check that it is the right one, so nothing was shared.",
        "Close OpenPlay on the other device and open it again. Then share again.",
    ),
    row(
        "The receiver showed no certificate",
        "That screen could not show who it is, so nothing was shared.",
        "Close OpenPlay on the other device and open it again. Then share again.",
    ),
    row(
        "Receiver certificate is not usable",
        "This computer could not check that screen, so nothing was shared.",
        "Close OpenPlay on the other device and open it again. Then share again.",
    ),
    row(
        "certificate fingerprint mismatch",
        "That screen could not prove that it is the one that was found, so nothing was shared.",
        NOT_PROVED,
    ),
    // Reaching it through a relay.
    row(
        "Could not connect directly to the receiver",
        "The two devices found no direct way to each other.",
        "Put both on the same VPN (such as Tailscale), then use Not listed? with the address \
         the VPN gives the other device.",
    ),
    row(
        "The relay knows no such ID",
        "That Reach ID is not known. It may be used up or too old.",
        "Ask for a new one.",
    ),
    row(
        "The ID has expired",
        "That Reach ID is too old.",
        "Ask for a new one.",
    ),
    row(
        "not a valid Reach ID",
        "That Reach ID has a typing mistake.",
        "Compare it with the one you were given.",
    ),
    row(
        "This ID has a typing mistake",
        "That Reach ID has a typing mistake.",
        "Compare it with the one you were given.",
    ),
    row(
        "The relay takes no more connections",
        "The relay is full right now.",
        "Try again in a few minutes.",
    ),
    row(
        "no trusted certificates",
        "This computer cannot check the relay, so it was not used.",
        "Install the system's updates, then try again.",
    ),
    row(
        "Type the address of the relay",
        "The address of the relay is missing.",
        "Type it as you were given it.",
    ),
    row(
        "Not a relay address",
        "That is not the address of a relay.",
        "Type it as you were given it, such as relay.example.org.",
    ),
    row(
        "STUN server ",
        "The STUN server cannot be read.",
        "Type it as you were given it, or leave it empty.",
    ),
    // Adding a screen by hand.
    row(
        "Invalid MAC address",
        "That is not a MAC address.",
        "Type it like this: aa:bb:cc:dd:ee:ff.",
    ),
    row(
        "Invalid IP address",
        "That is not an address.",
        "Type the address the other screen shows, such as 192.168.1.20.",
    ),
    row(
        "Invalid port",
        "That is not a port.",
        "Type a number from 1 to 65535, or the one the other screen shows.",
    ),
    row(
        "The list is full",
        "The list of screens is full, so this one was not added.",
        "Remove one you added by hand, or close OpenPlay and open it again. Then add this one.",
    ),
    // This computer's screen and sound.
    row(
        "User cancelled the screen selection",
        "No screen was chosen, so nothing was shared.",
        "Share again and choose what to share.",
    ),
    // Before "Capture failed": this is not about the permission.
    row(
        "cannot make an extra screen",
        "This Mac could not make the extra screen for Second Screen.",
        "Switch Second Screen off under More options, then share again. A macOS update may \
         have taken away what it needs.",
    ),
    row(
        "Capture failed",
        "OpenPlay could not take the picture of this screen.",
        SCREEN_PERMISSION,
    ),
    row(
        "Screen capture",
        "OpenPlay could not take the picture of this screen again.",
        SCREEN_PERMISSION,
    ),
    row(
        "Sound Only needs Linux",
        "Sound Only does not work on this computer yet.",
        "Switch Sound Only off under More options, then share again.",
    ),
    row(
        "Sound Only could not start",
        "OpenPlay could not take this computer's sound.",
        "Play something on this computer, check that you hear it, then share again.",
    ),
    row(
        "cannot capture this computer's sound",
        "OpenPlay could not take this computer's sound.",
        "Play something on this computer, check that you hear it, then share again.",
    ),
    row(
        "No suitable encoder found",
        "A part that OpenPlay needs is missing on this computer.",
        INSTALL,
    ),
    row(
        "Pipeline element not found",
        "A part that OpenPlay needs is missing on this computer.",
        INSTALL,
    ),
    row(
        "Sound failed",
        "The sound could not be sent to that device.",
        "Check that it is on and not in use by somebody else, then share again.",
    ),
    row(
        "Sound error",
        "The sound could not be sent to that device.",
        "Check that it is on and not in use by somebody else, then share again.",
    ),
    // Files.
    row(
        "Quick Send failed: files cannot be sent through a relay",
        "Files cannot be sent by themselves to a screen on another network.",
        "Share to it first, and send the files then.",
    ),
    row(
        "this computer could not open a connection for them",
        "This computer could not get ready to send files.",
        INSTALL,
    ),
    row(
        "Files cannot be sent to this receiver",
        "That screen cannot take files.",
        "Update OpenPlay on the other device, then send the files again.",
    ),
    row(
        "Files can be sent only to an OpenPlay receiver",
        "Files can be sent only to a device with OpenPlay on this network.",
        "Choose another screen in the list.",
    ),
    row(
        "before the files were sent",
        "The connection was lost before all files were sent.",
        FILES_AGAIN,
    ),
    row(
        "before all files were sent",
        "The connection was lost before all files were sent.",
        FILES_AGAIN,
    ),
    row(
        "There are no files to send",
        "There are no files to send.",
        "Choose the files again.",
    ),
    row(
        "There is no file to send",
        "There is no file in what you chose.",
        "Choose something else.",
    ),
    row(
        "has a name that cannot be sent",
        "A file or folder has a name that cannot be sent. Nothing was sent.",
        RENAME,
    ),
    row(
        "too many folders inside each other",
        "The folder has too many folders inside each other.",
        "Send the inner folders one by one.",
    ),
    row(
        "Too many files",
        "Those are too many files at once.",
        FEWER_FILES,
    ),
    row(
        "too large to send at once",
        "Those files are too large to send at once.",
        FEWER_FILES,
    ),
    row(
        "names are too long together",
        "A file is inside folders whose names are too long together.",
        "Send the file by itself.",
    ),
    row(
        "A file could not be read",
        "A file could not be read.",
        "Open it on this computer to check it, then send it again.",
    ),
    row(
        "Sending files was not allowed",
        "The person at the other screen said no to the files.",
        "Ask them to press Allow, then send the files again.",
    ),
    row(
        "This receiver cannot take files",
        "That screen cannot take files.",
        "Update OpenPlay on the other device, then try again.",
    ),
    row(
        "The receiver did not allow files",
        "That screen did not allow the files.",
        "Ask the person there, then send the files again.",
    ),
    row(
        "The receiver refused the files",
        "That screen refused the files: too many, too large, or a name it does not allow.",
        FEWER_FILES,
    ),
    row(
        "busy with another transfer",
        "That screen is busy with other files.",
        "Wait a little, then send the files again.",
    ),
    row(
        "did not arrive as it was sent",
        "A file did not arrive as it was sent, so the other screen did not keep it.",
        FILES_AGAIN,
    ),
    row(
        "stopped waiting for the files",
        "The other screen waited too long for the files.",
        FILES_AGAIN,
    ),
    row(
        "could not save a file",
        "The other device could not save a file. Its disk may be full.",
        "Make room there, then send the files again.",
    ),
    row(
        "stopped the transfer because of an error",
        "The other screen could not take the files.",
        FILES_AGAIN,
    ),
    row(
        "stopped files from this device",
        "The person at the other screen turned off files from this computer.",
        "Ask them before you send them again.",
    ),
    row(
        "The files were declined",
        "The person at the other screen said no to these files.",
        "Ask them to press Accept, then send the files again.",
    ),
    row(
        "Cancelled on the receiver",
        "The person at the other screen cancelled the files.",
        "Ask them before you send them again.",
    ),
    row(
        "The connection for files",
        "The files could not be sent.",
        FILES_AGAIN,
    ),
    row(
        "The file chooser could not be opened",
        "The window for choosing files could not be opened.",
        "Drop the files on this window instead while you share.",
    ),
    // Clipboard.
    row(
        "Sharing clipboards was not allowed",
        "The person at the other screen said no to sharing the clipboard.",
        "Ask them to press Allow, then try again.",
    ),
    row(
        "cannot share clipboards",
        "That screen cannot share the clipboard.",
        "Update OpenPlay on the other device, then try again.",
    ),
    row(
        "did not allow sharing clipboards",
        "That screen did not allow sharing the clipboard.",
        "Ask the person there, then try again.",
    ),
    row(
        "stopped sharing clipboards",
        "The person at the other screen turned off sharing the clipboard.",
        "Press Share clipboard to ask again.",
    ),
    row(
        "a connection for the clipboard",
        "The clipboard could not be shared.",
        "Press Share clipboard to try again.",
    ),
    row(
        "The connection for the clipboard",
        "The clipboard is no longer shared.",
        "Press Share clipboard to try again.",
    ),
    row(
        "in a way that is not understood",
        "The two devices did not understand each other.",
        "Update OpenPlay on both, then try again.",
    ),
    row(
        "The clipboard could not be read",
        "There is no text on the clipboard, or it could not be read.",
        "Copy some text, then press Send clipboard again.",
    ),
    row(
        "The clipboard has no text to send",
        "There is no text on the clipboard.",
        "Copy some text first.",
    ),
    row(
        "is too long to send",
        "The copied text is too long to send.",
        "Copy a shorter part, or send it as a file.",
    ),
    row(
        "Only plain text can be sent",
        "Only plain text can be sent.",
        "Copy the text without pictures.",
    ),
    row(
        "control characters",
        "The copied text has hidden characters that cannot be sent.",
        "Copy it as plain text.",
    ),
    row(
        "That text was just shared",
        "That text was just shared, so it was not sent again.",
        "Copy something else to send it.",
    ),
    row(
        "Too many sends",
        "That was too often in a short time.",
        "Wait a few seconds, then try again.",
    ),
    row(
        "marked as a secret",
        "That copy is marked as a secret, so it was not sent.",
        "Copy it by hand if you really want to send it.",
    ),
    row(
        "Clipboards are not shared",
        "The clipboard is not shared with that screen.",
        "Press Share clipboard first.",
    ),
    row(
        "waited too long and was not put on the clipboard",
        "Text from the other screen came while this window was hidden, and it is gone now.",
        "Ask for it again, and keep this window in front.",
    ),
    // A file on a TV.
    row(
        "That file does not exist",
        "That file does not exist.",
        "Check the path, or drop the file here.",
    ),
    row(
        "not a video, music or picture file",
        "That is not a video, a song or a picture this can send.",
        "Choose another file.",
    ),
    row(
        "UPnP error",
        "The TV refused the file.",
        "Try another file. The TV may not know this kind.",
    ),
    row(
        "cannot play this file",
        "The TV cannot play this file.",
        "Try another file.",
    ),
    row(
        "The TV did not start playing",
        "The TV did not start playing the file.",
        "Check that the TV is on, then press Play a file again.",
    ),
    row(
        "The TV stopped answering",
        "The TV no longer answers.",
        "Check that it is on and on the same Wi-Fi, then try again.",
    ),
    row(
        "the device did not answer in time",
        "The TV did not answer.",
        "Check that it is on and on the same Wi-Fi, then try again.",
    ),
    // Asking again, for files and for the clipboard.
    row(
        "busy with another question",
        "The other screen is showing another question.",
        "Try again when it has been answered.",
    ),
    row(
        "Could not reach the receiver. Try again",
        "The other screen could not be asked.",
        TRY_AGAIN,
    ),
    // TVs without OpenPlay.
    row(
        "Receiver does not support mirroring",
        "That device cannot show a screen.",
        TV_DOES_NOT,
    ),
    row(
        "Pairing error",
        "That TV did not let this computer in.",
        "It may need a password or a sign-in that OpenPlay does not have. Try another screen.",
    ),
    row(
        "AirPlay",
        "That TV did not take the picture.",
        "Check that it is on and not in use by somebody else, then share again.",
    ),
    row(
        "Receiver has no Wi-Fi Direct address",
        "That TV did not say how to reach it.",
        "Switch the TV off and on, wait till it is in the list again, then share.",
    ),
    row(
        "only available on Linux",
        "This computer cannot reach that kind of TV yet.",
        "Choose another screen in the list.",
    ),
    row(
        "Miracast",
        "That TV did not take the picture.",
        "Switch screen sharing on at the TV, then share again.",
    ),
    row(
        "P2P negotiation failed",
        "That TV did not take the picture.",
        "Switch screen sharing on at the TV, then share again.",
    ),
    row(
        "relay",
        "The relay did not connect the two devices.",
        "Check its address and this computer's internet connection, then try again.",
    ),
    // The connection.
    row(
        "the session closed",
        "The connection to the other device was lost.",
        ANSWERS_NOT,
    ),
    row(
        "closed the session",
        "The other device closed the connection.",
        ANSWERS_NOT,
    ),
    row(
        "closed the connection before it began",
        "The other device closed the connection before it began. It may be handling too many \
         connections from this computer.",
        "Wait a few seconds, then try again.",
    ),
    row(
        "Check the address and port",
        "The address you typed did not answer.",
        "Check the address and port, that OpenPlay is open on the other computer, and that \
         its firewall lets this port in. Then try again.",
    ),
    row(
        "Could not reach the receiver on any advertised address",
        "The other device did not answer.",
        ANSWERS_NOT,
    ),
    row(
        "Receiver has no reachable address",
        "The other device cannot be reached from here.",
        ANSWERS_NOT,
    ),
    row(
        "closed the connection",
        "The other device closed the connection.",
        ANSWERS_NOT,
    ),
    row(
        "Signaling closed",
        "The connection to the other device was lost.",
        ANSWERS_NOT,
    ),
    row(
        "could not send video",
        "The connection to the other device was lost.",
        SHARE_AGAIN,
    ),
    row(
        "Peer connection",
        "The connection to the other device was lost.",
        ANSWERS_NOT,
    ),
    // Faults of our own.
    row(
        "unusable answer",
        "The two devices did not understand each other.",
        "Update OpenPlay on both, then share again.",
    ),
    row(
        "WebRTC event channel closed",
        "OpenPlay had a fault and no longer shares.",
        RESTART,
    ),
    row(
        "internal error",
        "OpenPlay had a fault and no longer shares.",
        RESTART,
    ),
    row(
        "Casting error",
        "OpenPlay had a fault and no longer shares.",
        RESTART,
    ),
    row(
        "ended unexpectedly",
        "OpenPlay had a fault and no longer shares.",
        RESTART,
    ),
    row(
        "Casting ended: ",
        "The other device closed the connection.",
        SHARE_AGAIN,
    ),
];

/// For a text that no row knows. The person still gets a next step, and the text
/// itself is under "Details".
static UNKNOWN: Row = row("", "That did not work.", RESTART);

/// Added when the ID typed for the cast is used up.
const ID_IS_USED: &str = "A Reach ID works only once";

fn find(raw: &str) -> &'static Row {
    TABLE
        .iter()
        .find(|row| raw.contains(row.raw))
        .unwrap_or(&UNKNOWN)
}

/// The words for a screen, called `who`, that says how many seconds this
/// computer has to wait after a refused try: what happened, and what to do.
/// `None` for any other text. The number is not in [`TABLE`], whose words are
/// fixed.
fn wait(who: &str, raw: &str) -> Option<(String, &'static str)> {
    let secs = told_wait(raw)?;
    let unit = if secs == 1 { "second" } else { "seconds" };
    let next = if raw.contains("send the files again") {
        "Then send the files again."
    } else {
        "Then share again."
    };
    Some((
        format!("{who} asks you to wait {secs} {unit} after a refused try."),
        next,
    ))
}

/// The words for a file whose name cannot be sent: the sentence of the
/// casting code itself, which names the file and says what is wrong with its
/// name, and what to do. `None` for any other text. The name is not in
/// [`TABLE`], whose words are fixed.
fn bad_name(raw: &str) -> Option<(String, &'static str)> {
    let start = raw.find('"')?;
    let end = raw.find(" Rename it and try again.")?;
    let told = raw.get(start..end)?;
    told.contains("has a name that cannot be sent: ")
        .then(|| (told.to_string(), RENAME))
}

/// The words for `raw`, with `raw` itself under "Details".
pub(super) fn problem(name: &str, raw: &str) -> Problem {
    if let Some((what, next)) = wait(name, raw).or_else(|| bad_name(raw)) {
        return Problem::new(what, next).with_details(raw);
    }
    let row = find(raw);
    let mut next = row.next.to_string();
    if raw.contains(ID_IS_USED) {
        next.push_str(" A Reach ID works only once, so ask for a new one.");
    }
    Problem::new(format!("{name}: {}", row.what), next).with_details(raw)
}

/// The words for `raw` on one line, for a place with no room for "Details".
pub(super) fn line(raw: &str) -> String {
    if let Some((what, next)) = wait("That screen", raw).or_else(|| bad_name(raw)) {
        return format!("{what} {next}");
    }
    let row = find(raw);
    format!("{} {}", row.what, row.next)
}

/// How a cast that is over is told: as news, if somebody wanted it to end, and as a
/// problem if not.
#[derive(Debug, PartialEq)]
pub(super) enum Over {
    News(String),
    Problem(Problem),
}

/// What to say about the last status of the cast to `name`.
pub(super) fn over(name: &str, raw: &str) -> Over {
    let news = match raw {
        "Casting stopped" | "Casting stopped by user" => format!("No longer sharing to {name}."),
        "Casting ended" | "Sound ended" => format!("Sharing to {name} is over."),
        "The receiver ended the cast" => {
            format!("Sharing to {name} is over. It was closed on that screen.")
        }
        "Casting ended: time limit reached" => {
            format!("Sharing to {name} is over: the time you set is up.")
        }
        "Quick Send stopped" | "Quick Send ended: Cancelled." => {
            format!("No longer sending files to {name}.")
        }
        "Quick Send ended" => format!("Sending files to {name} is over."),
        _ => match raw.strip_prefix("Quick Send ended: ") {
            Some(sent) if sent.ends_with("file sent") || sent.ends_with("files sent") => {
                format!("{sent} to {name}.")
            }
            _ => return Over::Problem(problem(name, raw)),
        },
    };
    Over::News(news)
}

/// How the state of a running cast is told: the words before the screen's name, and
/// a sentence. No sentence has one of the words by which a cast is known to be over.
pub(super) fn live(control: &CastControl, files_only: bool, raw: &str) -> (&'static str, String) {
    let reconnecting = raw.starts_with("Connection lost");
    let sharing = control.is_streaming() && !reconnecting && !control.is_stopped();
    let heading = match (files_only, sharing) {
        (true, _) => "Sending files to",
        (false, true) => "Sharing to",
        (false, false) => "Connecting to",
    };
    if sharing && !files_only {
        let sound_only = control.stats().as_ref().is_some_and(CastStats::sound_only);
        let text = if sound_only {
            "This computer's sound is played there now."
        } else {
            "Your screen is shown there now."
        };
        return (heading, text.to_string());
    }
    let text = LIVE
        .iter()
        .find(|(piece, _)| raw.contains(piece))
        .map_or("One moment...", |(_, text)| *text);
    (heading, text.to_string())
}

/// The states of a cast on its way, as the casting code names them.
const LIVE: &[(&str, &str)] = &[
    ("Starting", "Getting your screen ready..."),
    (
        "Waiting for Allow",
        "Now press Allow on the other screen. This waits until somebody does.",
    ),
    ("Type the code", "Type the code the other screen shows."),
    ("Checking the code", "Checking the code..."),
    (
        "No picture",
        "This computer gives no picture of its screen yet. You can wait, or stop and try again.",
    ),
    (
        "Connection lost",
        "The connection was lost. Trying again. The other screen may ask for Allow again.",
    ),
    ("for files only", "Connected. The files are on their way."),
    (
        "sound service",
        "Looking for the way to play sound there...",
    ),
    ("Connecting", "Connecting..."),
    ("Forming", "Connecting..."),
    ("Stopping", "Stopping..."),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// The sources whose texts end up in this window.
    const SOURCES: [&str; 27] = [
        include_str!("add_dialog.rs"),
        include_str!("casts.rs"),
        include_str!("clipboard.rs"),
        include_str!("files.rs"),
        include_str!("media.rs"),
        include_str!("reach_dialog.rs"),
        include_str!("../control.rs"),
        include_str!("../casting/mod.rs"),
        include_str!("../casting/airplay.rs"),
        include_str!("../casting/airplay_audio.rs"),
        include_str!("../casting/miracast.rs"),
        include_str!("../casting/openplay/mod.rs"),
        include_str!("../casting/openplay/clipboard.rs"),
        include_str!("../casting/openplay/connect.rs"),
        include_str!("../casting/openplay/files.rs"),
        include_str!("../casting/openplay/handshake.rs"),
        include_str!("../casting/openplay/reach.rs"),
        include_str!("../casting/openplay/session.rs"),
        // Other crates whose texts a cast passes on.
        include_str!("../../../../media/openplay-capture/src/lib.rs"),
        include_str!("../../../../media/openplay-capture/src/virtual_display.rs"),
        include_str!("../../../../media/openplay-pipeline/src/lib.rs"),
        include_str!("../../../../media/openplay-pipeline/src/webrtc.rs"),
        include_str!("../../../../protocols/openplay-airplay/src/lib.rs"),
        include_str!("../../../../protocols/openplay-dlna/src/lib.rs"),
        include_str!("../../../../protocols/openplay-dlna/src/session.rs"),
        include_str!("../../../../net/openplay-reach/src/id.rs"),
        include_str!("../../../../net/openplay-reach/src/client.rs"),
    ];

    /// `source` without its tests and with its broken lines joined, so that a text
    /// written over two lines is found.
    fn texts_of(source: &str) -> String {
        let code = source.split("#[cfg(test)]\nmod tests").next().unwrap_or("");
        let mut joined = String::new();
        let mut lines = code.lines().peekable();
        while let Some(line) = lines.next() {
            let line = if joined.ends_with('\u{1}') {
                joined.pop();
                line.trim_start()
            } else {
                line
            };
            match line.strip_suffix('\\') {
                Some(start) if lines.peek().is_some() => {
                    joined.push_str(start);
                    joined.push('\u{1}');
                }
                _ => {
                    joined.push_str(line);
                    joined.push('\n');
                }
            }
        }
        joined
    }

    /// The texts in quotes that follow one of `starts` in `code`.
    fn quoted_after<'a>(code: &'a str, starts: &[&str]) -> Vec<&'a str> {
        let mut found = Vec::new();
        for start in starts {
            for (at, _) in code.match_indices(start) {
                let rest = code[at + start.len()..].trim_start();
                let rest = rest.strip_prefix("&format!(").unwrap_or(rest);
                if let Some(text) = rest.strip_prefix('"') {
                    found.push(text.split('"').next().unwrap_or(""));
                }
            }
        }
        found
    }

    #[test]
    fn every_row_says_what_happened_and_what_to_do_in_plain_sentences() {
        for row in TABLE.iter().chain([&UNKNOWN]) {
            for text in [row.what, row.next] {
                assert!(text.len() > 8, "{:?}: {text:?}", row.raw);
                assert!(text.ends_with('.'), "{text:?}");
                assert!(!text.contains("  "), "{text:?}");
                assert!(text.starts_with(char::is_uppercase), "{text:?}");
                for technical in [
                    "receiver",
                    "sender",
                    "certificate",
                    "WebRTC",
                    "H.264",
                    "pipeline",
                    "AirPlay",
                    "Miracast",
                    "{",
                ] {
                    assert!(!text.contains(technical), "{technical} in {text:?}");
                }
            }
        }
    }

    /// A row whose text nobody writes any more explains nothing.
    #[test]
    fn every_row_matches_a_text_that_exists_and_no_row_hides_another() {
        let mut all: String = SOURCES.into_iter().map(texts_of).collect();
        // The words of the check itself.
        all += &texts_of(include_str!("../../../../core/openplay-crypto/src/tls.rs"));
        let mut wrong = Vec::new();
        for row in TABLE {
            if !all.contains(row.raw) {
                wrong.push(format!("nothing says {:?}", row.raw));
            }
            if !std::ptr::eq(find(row.raw), row) {
                wrong.push(format!(
                    "{:?} is hidden by {:?}",
                    row.raw,
                    find(row.raw).raw
                ));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Every reason the casting code can end with has a row of its own.
    #[test]
    fn no_reason_of_the_casting_code_is_left_without_words() {
        let mut checked = 0;
        let mut unknown = Vec::new();
        for source in SOURCES {
            let code = texts_of(source);
            let raws = quoted_after(
                &code,
                &[
                    "bail!(",
                    "anyhow!(",
                    "fail_cast(",
                    "let raw =",
                    "NOT_READ: &str =",
                    "NotSent(",
                    "NotShared(",
                    "self.finish(control,",
                    "self.end(control,",
                    "set_clipboard_note(",
                    "add_error = Some(",
                    "=> \"",
                ],
            );
            for raw in raws {
                let own = raw.is_empty()
                    || raw.contains("stopped by user")
                    || raw == "Cancelled."
                    || raw.starts_with("Sending the clipboard")
                    || raw.starts_with('{');
                if own {
                    continue;
                }
                checked += 1;
                if std::ptr::eq(find(raw), &UNKNOWN) {
                    unknown.push(raw.to_string());
                }
            }
        }
        assert!(unknown.is_empty(), "no words for {unknown:#?}");
        assert!(checked > 40, "only {checked} texts were found");
    }

    #[test]
    fn a_wanted_end_is_news_and_any_other_a_problem_with_the_raw_text_kept_apart() {
        for (raw, said) in [
            ("Casting stopped", "No longer sharing to TV."),
            ("Casting ended", "Sharing to TV is over."),
            (
                "The receiver ended the cast",
                "Sharing to TV is over. It was closed on that screen.",
            ),
            (
                "Casting ended: time limit reached",
                "Sharing to TV is over: the time you set is up.",
            ),
            ("Quick Send ended: 2 files sent", "2 files sent to TV."),
        ] {
            assert_eq!(over("TV", raw), Over::News(said.to_string()));
        }
        let raw = "Casting failed: Could not reach the receiver on any advertised address \
                   (192.168.1.5:7290: timed out)";
        let Over::Problem(p) = over("TV", raw) else {
            panic!("a cast that failed is a problem");
        };
        assert!(p.what.contains("did not answer"), "{p:?}");
        assert!(!format!("{}{}", p.what, p.next).contains("192.168"));
        assert_eq!(p.details.as_deref(), Some(raw));

        // Wrapped by the relay's own words, the reason itself is told.
        let Over::Problem(p) = over(
            "TV",
            "Casting failed: Wrong code. Cast again to get a new one. A Reach ID works only once. \
             To cast again, ask for a new one",
        ) else {
            panic!("a wrong code is a problem");
        };
        assert!(p.what.contains("not the code") && p.next.contains("ask for a new one"));
        // Never seen before: still a next step.
        let p = problem("TV", "0x80070005");
        assert_eq!(p.next, UNKNOWN.next);
        assert!(!p.what.contains("0x"));
    }

    /// A screen that says how long the wait is has its number told, with its
    /// name, and never more than the longest wait a screen really gives.
    #[test]
    fn a_wait_after_a_refused_try_is_told_in_seconds() {
        let raw = "Casting failed: The receiver asks you to wait 40 seconds after a refused \
                   try. Then cast again";
        let Over::Problem(p) = over("Living Room", raw) else {
            panic!("a wait is a problem");
        };
        assert_eq!(
            p.what,
            "Living Room asks you to wait 40 seconds after a refused try."
        );
        assert_eq!(p.next, "Then share again.");
        assert_eq!(p.details.as_deref(), Some(raw));
        assert_eq!(
            line(raw),
            "That screen asks you to wait 40 seconds after a refused try. Then share again."
        );

        let files = "Quick Send failed: The receiver asks you to wait 1 second after a refused \
                     try. Then send the files again";
        let p = problem("TV", files);
        assert_eq!(p.what, "TV asks you to wait 1 second after a refused try.");
        assert_eq!(p.next, "Then send the files again.");

        let years = "The receiver asks you to wait 4000000000 seconds after a refused try. \
                     Then cast again";
        assert_eq!(
            problem("TV", years).what,
            "TV asks you to wait 120 seconds after a refused try."
        );

        // With no number, the words that name both causes stay.
        let busy = "The receiver cannot take this cast right now. It may be busy with another \
                    device, or making you wait after a refused try. Wait a little and cast again";
        let p = problem("TV", busy);
        assert_eq!(
            p.what,
            "TV: That screen is busy, or it makes you wait after a refused try."
        );
        assert_eq!(p.next, "Wait a little, then share again.");
    }

    /// Another device may be posing as the one that was found, so never "check the
    /// Wi-Fi and share again".
    #[test]
    fn a_screen_with_another_certificate_is_not_told_as_one_that_does_not_answer() {
        let (theirs, found) = ("ab".repeat(32), "cd".repeat(32));
        let raw = format!(
            "Casting failed: Could not reach the receiver on any advertised address \
             (192.168.1.5:7290: Connection failed: WebSocket connect failed: IO error: \
             certificate fingerprint mismatch: receiver presented {theirs}, mDNS advertised \
             {found})"
        );
        let Over::Problem(p) = over("TV", &raw) else {
            panic!("it is a problem");
        };
        assert!(p.what.contains("could not prove"), "{p:?}");
        assert_eq!(p.next, NOT_PROVED);
        let details = p.details.expect("the raw text");
        assert!(details.contains("fingerprint mismatch"));
        assert!(
            !details.contains(&theirs) && !details.contains(&found),
            "{details}"
        );
    }

    #[test]
    fn a_running_cast_is_never_told_as_one_that_is_over() {
        // Also what its card says of files and the clipboard, and what is said of
        // another cast while this one goes on.
        let news = [
            "Casting stopped",
            "Casting ended",
            "The receiver ended the cast",
            "Casting ended: time limit reached",
            "Quick Send stopped",
            "Quick Send ended",
            "Quick Send ended: 1 file sent",
        ]
        .map(|raw| match over("TV", raw) {
            Over::News(news) => news,
            Over::Problem(p) => panic!("{p:?}"),
        });
        let mut wrong = Vec::new();
        for text in LIVE
            .iter()
            .map(|(_, text)| *text)
            .chain(TABLE.iter().flat_map(|row| [row.what, row.next]))
            .chain(news.iter().map(String::as_str))
        {
            let lower = text.to_lowercase();
            if ["ended", "failed", "stopped", "error"]
                .iter()
                .any(|w| lower.contains(w))
            {
                wrong.push(text);
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
        let control = CastControl::new(None);
        let (heading, text) = live(&control, false, "Connecting to OpenPlay receiver...");
        assert_eq!((heading, text.as_str()), ("Connecting to", "Connecting..."));
        control.mark_streaming();
        assert_eq!(live(&control, false, "Casting").0, "Sharing to");
        // The line of an AirPlay cast stays as it was while it runs.
        assert_eq!(
            live(&control, false, "Connecting to AirPlay receiver...").0,
            "Sharing to"
        );
        assert_eq!(
            live(&control, false, "Connection lost — reconnecting...").0,
            "Connecting to"
        );
    }

    /// A file whose name cannot be sent is named in the window, with the
    /// reason for that name, and not only under "Details".
    #[test]
    fn a_file_with_a_bad_name_is_named_with_its_reason() {
        let raw = "Quick Send failed: \"a:b.txt\" has a name that cannot be sent: it has ':' in \
                   it. Nothing was sent. Rename it and try again.";
        let told =
            "\"a:b.txt\" has a name that cannot be sent: it has ':' in it. Nothing was sent.";
        let p = problem("TV", raw);
        assert_eq!((p.what.as_str(), p.next.as_str()), (told, RENAME));
        assert_eq!(line(raw), format!("{told} {RENAME}"));
        // The sentence with no name in it keeps the fixed words.
        let p = problem("TV", "has a name that cannot be sent");
        assert!(p.what.contains("Nothing was sent"), "{p:?}");
    }
}
