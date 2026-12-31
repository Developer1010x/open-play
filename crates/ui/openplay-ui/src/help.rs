//! The words of the Help page: how to share, how to show another screen, and what
//! to do about the four most common problems.

/// Steps for sending this screen to another one.
pub(crate) const SHARE: [&str; 4] = [
    "Open OpenPlay on both devices. Both must be on the same Wi-Fi.",
    "On the other device press Receive, then Start receiving.",
    "On this device press Share, choose the other screen by its name, then press the big Share button.",
    "Somebody at the other screen presses Allow. If it shows a code, type it here.",
];

/// Steps for showing another screen on this one.
pub(crate) const RECEIVE: [&str; 4] = [
    "On this device press Receive, then Start receiving.",
    "On the other device press Share and choose the name of this one.",
    "Look here at who is asking. Press Allow only if you know them.",
    "If a code is shown here, type it on the other device.",
];

/// The four most common problems, each with what to do.
pub(crate) const PROBLEMS: [(&str, &str); 4] = [
    (
        "The other screen is not in the list",
        "Check that OpenPlay is open there and Start receiving was pressed. Check that both \
         devices are on the same Wi-Fi, and not on a guest Wi-Fi. Then press Not listed? on \
         the Share page.",
    ),
    (
        "It says no, or the code is wrong",
        "Ask the person at the other screen to press Allow. Share again, and type the new \
         code that is shown there. Each code works only once.",
    ),
    (
        "The picture is slow or stops",
        "Move closer to the Wi-Fi. On the Share page open More options and choose Save data, \
         then share again.",
    ),
    (
        "There is no sound",
        "Tick Share sound too before you share. It is shown only where it can work: not on a \
         Mac yet, and not for a TV without OpenPlay. Check the volume of the other screen also.",
    ),
];
